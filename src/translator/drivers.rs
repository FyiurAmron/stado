use crate::{discover, lower, mz, overlays, reloc, Driver, Image, Insn, Op, Opcode, Plan, Reg};
use std::collections::{BTreeMap, BTreeSet};
use std::fmt::Write;

fn word(d: &[u8], at: usize) -> usize {
    usize::from(u16::from_le_bytes([d[at], d[at + 1]]))
}

pub(crate) mod broderbund;
mod microprose;
use microprose::bind_slots;
pub(crate) use microprose::{decode, parse, table};
pub(crate) fn attach(
    exe: &mz::Executable,
    plan: &mut Plan,
    mut end: usize,
) -> Result<Vec<Driver>, String> {
    let Some(table) = table(&exe.image)? else {
        return if exe.drivers.is_empty() {
            Ok(vec![])
        } else {
            Err("missing driver installer".into())
        };
    };
    let mut next = table.installer;
    while next < table.limit {
        let Some(i) = plan.code.get(&next) else {
            return Err("unreachable driver installer".into());
        };
        next += i.bytes.len();
    }
    if next != table.limit {
        return Err("unreachable driver installer".into());
    }
    let d = &exe.image.code;
    let mut drivers = exe.drivers.clone();
    let mut slots = BTreeMap::<usize, Vec<usize>>::new();
    let mut files = BTreeSet::new();
    for module in &mut drivers {
        if !files.insert(&module.file) {
            return Err("duplicate driver file".into());
        }
        let base = end.next_multiple_of(16);
        module.base = base;
        let image = Image {
            code: module.file[module.header..].to_vec(),
            cs: 0,
            ip: module.exports[0],
            relocs: module.relocs.clone(),
        };
        end = base + image.code.len();
        let entries = module.exports.iter().map(|&ip| (0, ip)).collect();
        let mut part = discover::driver(&image, entries)?;
        saved_ip(&mut part);
        for i in part.code.values() {
            if matches!(i.opcode, Opcode::Lcall | Opcode::Ljmp)
                && i.ops.len() == 2
                && !(matches!(i.bytes.as_slice(), [0x9a | 0xea, _, _, 0, 0])
                    && image.relocs.contains(&(i.at + 3)))
            {
                return Err("unsupported immediate far transfer in driver".into());
            }
        }
        overlays::merge(plan, part, base, None);
        for (index, &ip) in module.exports.iter().enumerate() {
            let slot = module.first + index;
            let pos = table.pointer(d, slot)?;
            slots.entry(pos).or_default().push(base + usize::from(ip));
        }
    }
    bind_slots(&exe.image, plan, table, &slots)?;
    Ok(drivers)
}

// A near helper can POP SI on entry and tail-jump through the return
// address. Require straight-line preservation of SI along the fallthrough
// path, and use only continuations of calls to that POP.
fn saved_ip(plan: &mut Plan) {
    for (&at, i) in &plan.code {
        if i.bytes != [0xff, 0xe6] {
            continue;
        }
        let mut next = at;
        for (&p, j) in plan.code.range(..at).rev() {
            if p + j.bytes.len() != next || !j.fallthrough || j.opcode.is_call() {
                break;
            }
            if j.bytes == [0x5e] {
                let returns = plan
                    .code
                    .values()
                    .filter(|k| k.opcode == Opcode::Call && k.targets == [p])
                    .map(|k| k.at + k.bytes.len());
                plan.indirect.entry(at).or_default().extend(returns);
                break;
            }
            if j.ops.contains(&Op::Reg(Reg::SI)) || j.opcode.is_string() {
                break;
            }
            next = p;
        }
    }
}

fn original(image: &Image, i: &Insn) -> Result<String, String> {
    lower::lower(&reloc::patch(image, i)?)
        .ok_or_else(|| format!("unsupported patch at {:#x}", i.at))
}

pub(crate) fn seams(image: &Image, plan: &mut Plan) -> Result<(), String> {
    let Some(link) = &plan.link else {
        return Ok(());
    };
    if link.drivers.is_empty() {
        return Ok(());
    }
    for driver in &link.drivers {
        let base = driver.base;
        let span = base..base + driver.file.len() - driver.header;
        let limit = plan
            .code
            .range(span.clone())
            .map(|(&at, i)| at - base + i.bytes.len())
            .max()
            .unwrap();
        for (&at, i) in plan.code.range(span.clone()) {
            let end = at + i.bytes.len();
            if let Some(&fixup) = image.relocs.range(at.saturating_sub(1)..end).next() {
                // Code and data use the same caller-supplied relocation
                // factor. Read the loaded immediate directly from RAM.
                if matches!(i.bytes.as_slice(), [0xb8..=0xbf, _, _]) && fixup == at + 1 {
                    reloc::patch(image, i)?;
                    let body = crate::operand::write(&i.ops[0], "GetMemW(CS, ip-2)").unwrap();
                    plan.seams.insert(at, body);
                } else if let [op @ (0x9a | 0xea), lo, hi, 0, 0] = i.bytes.as_slice() {
                    // A direct edge is valid only for a relocation to this
                    // module's own code segment. DOS supplies the factor.
                    reloc::patch(image, i)?;
                    let push = if *op == 0x9a {
                        "PushWord(sregs[CS]); PushWord(ip);"
                    } else {
                        ""
                    };
                    let offset = u16::from_le_bytes([*lo, *hi]);
                    plan.seams.insert(at,format!(
                        "if (GetMemW(CS, ip-2) != sregs[CS]) tpc_trap(\"invalid driver code segment\", {at}); {push} ip = {offset};"
                    ));
                } else {
                    return Err(format!("unsupported driver relocation at {fixup:#x}"));
                }
            }
            if let [Op::Mem {
                seg: Reg::CS,
                base: Reg::BX,
                index: Reg::Absent,
                width: 2,
                ..
            }, Op::Reg(Reg::AX)] = i.ops.as_slice()
            {
                if i.opcode == Opcode::Mov {
                    let addr = crate::operand::address(&i.ops[0]).unwrap();
                    let store = original(image, i)?;
                    plan.seams.insert(at,format!(
                        "uint16_t pos = {addr}; if (pos < {limit} || pos+2u > {}) tpc_trap(\"driver table store outside data\", {at}); {store}",
                        span.len()
                    ));
                }
            }
            // Drivers select a byte raster operation by patching only the
            // opcode of a byte store to ES:[DI]. Compile each supported operation;
            // the store and all flag side effects remain guest-visible.
            if let (
                Opcode::Mov,
                [Op::Mem {
                    seg: Reg::CS,
                    base: Reg::Absent,
                    index: Reg::Absent,
                    disp,
                    width: 1,
                }, Op::Reg(
                    Reg::AH | Reg::AL | Reg::BH | Reg::BL | Reg::CH | Reg::CL | Reg::DH | Reg::DL,
                )],
            ) = (i.opcode, i.ops.as_slice())
            {
                let patch = base + *disp as u16 as usize;
                let Some(pixel) = plan.code.get(&patch.wrapping_sub(1)) else {
                    continue;
                };
                if pixel.at < base
                    || !matches!(pixel.bytes.as_slice(), [0x26, 0x88 | 0x20 | 0x08 | 0x30, modrm] if modrm & 0xc7 == 0x05)
                    || patch + 2 > span.end
                {
                    continue;
                }
                if image
                    .relocs
                    .range(pixel.at.saturating_sub(1)..patch + 2)
                    .next()
                    .is_some()
                {
                    return Err(format!(
                        "relocation in driver pixel operation at {patch:#x}"
                    ));
                }
                plan.seams.insert(at, original(image, i)?);
                let mut body = String::from("switch (GetMemB(CS, ip-2)) {");
                for (value, opcode) in [
                    (0x88, Opcode::Mov),
                    (0x20, Opcode::And),
                    (8, Opcode::Or),
                    (0x30, Opcode::Xor),
                ] {
                    let mut op = pixel.clone();
                    op.opcode = opcode;
                    op.bytes[1] = value;
                    let code = lower::lower(&op).ok_or("unsupported pixel operation")?;
                    write!(body, " case {value}: {code} break;").unwrap();
                }
                write!(
                    body,
                    " default: tpc_trap(\"unknown driver pixel operation\", {patch}); }}"
                )
                .unwrap();
                plan.seams.insert(pixel.at, body);
            }
        }
    }
    Ok(())
}

pub(crate) fn source(out: &mut String, drivers: &[Driver]) {
    if drivers.is_empty() {
        return;
    }
    out.push_str("#include \"driver.h\"\nstatic struct dos_driver drivers[] = {\n");
    for driver in drivers {
        writeln!(
            out,
            "{{ .base = {}, .size = {}, .header = {}, .file = (const unsigned char[]){{",
            driver.base,
            driver.file.len(),
            driver.header
        )
        .unwrap();
        for row in driver.file.chunks(16) {
            for byte in row {
                write!(out, "0x{byte:02x},").unwrap();
            }
            out.push('\n');
        }
        writeln!(
            out,
            "}}, .count = {}, .fixups = (const uint16_t[]){{",
            driver.relocs.len()
        )
        .unwrap();
        for fix in &driver.relocs {
            write!(out, "{fix},").unwrap();
        }
        out.push_str("} },\n");
    }
    out.push_str("};\n#include \"driver_table.h\"\n");
}

// CMP BX,max; JG/JA past the call; save registers and load DS; SHL BX,1;
// CALL CS:[BX+table]. The signed guard assumes a nonnegative argument.
fn indexed_calls(image: &Image, site: usize) -> Option<BTreeSet<usize>> {
    let [0x2e, 0xff, 0x97, l, h] = *image.code.get(site..site + 5)? else {
        return None;
    };
    let before = &image.code[..site];
    let before = match before {
        [rest @ .., 0x33, 0xc0, 0x2e, 0xa3, _, _] | [rest @ .., 0x33, 0xc0] => rest,
        _ => before,
    };
    let [saved @ .., 0x1e, 0xb8, _, _, 0x8e, 0xd8, 0xd1, 0xe3] = before else {
        return None;
    };
    let guard = match saved {
        [rest @ .., 0x57, 0x56] | [rest @ .., 0x56, 0x57] => rest,
        _ => saved,
    };
    let [.., 0x83, 0xfb, max @ 0..=127, 0x7f | 0x77, skip] = guard else {
        return None;
    };
    if *skip > 127 || guard.len() + usize::from(*skip) < site + 5 {
        return None;
    }
    let base = usize::from(u16::from_le_bytes([l, h]));
    near_table(image, base, usize::from(*max) + 1)
}

fn near_table(image: &Image, base: usize, count: usize) -> Option<BTreeSet<usize>> {
    let end = base + count * 2;
    if image
        .relocs
        .range(base.saturating_sub(1)..end)
        .next()
        .is_some()
    {
        return None;
    }
    image
        .code
        .get(base..end)?
        .chunks_exact(2)
        .map(|p| {
            let target = word(p, 0);
            (target < image.code.len() && !(base..end).contains(&target)).then_some(target)
        })
        .collect()
}

// A near callback slot can be assigned either an immediate offset or a
// register just loaded with LEA. Only combine stores to the same CS word
// in this module. Segment fixups cannot be near offsets.
pub(crate) fn resolve(
    image: &Image,
    code: &crate::Code,
    visited: &BTreeSet<discover::Address>,
) -> BTreeMap<usize, BTreeSet<usize>> {
    let mut targets = crate::indirect::resolve(image, code, visited);
    for (&site, call) in code {
        let table = match (&image.code[..site], call.bytes.as_slice()) {
            (
                [.., 0x8b, 0xe8, 0x81, 0xe5, 0xff, 0, 0xd1, 0xe5, 0x3e, 0x8b, 0xae, l, h],
                [0xff, 0xe5],
            ) if usize::from(u16::from_le_bytes([*l, *h])) + 16 + 13 == site => Some((*l, *h, 8)),
            (
                [.., 0x3c, n, 0x76, 3, 0x1f, 0x5d, 0xcb, 0x8b, 0xe8, 0x81, 0xe5, 0xff, 0, 0xd1, 0xe5],
                [0x2e, 0xff, 0xa6, l, h],
            ) => Some((*l, *h, usize::from(*n) + 1)),
            (
                [.., 0x3c, 7, 0x76, 4, 0xb1, 4, 0xd2, 0xe8, 0x8b, 0xf0, 0x81, 0xe6, 0xff, 0, 0xd1, 0xe6, 0x8b, 0x8c, l, h],
                [0xff, 0xd1],
            ) => Some((*l, *h, 16)),
            _ => None,
        };
        if let Some((l, h, n)) = table {
            if let Some(entries) = near_table(image, usize::from(u16::from_le_bytes([l, h])), n) {
                targets.entry(site).or_default().extend(entries);
            }
        }
        // CMP AX,max; JBE over the default jump; double AX and copy to DI.
        if let [0x2e, 0xff, 0xa5, l, h] = call.bytes.as_slice() {
            if let [.., 0x3d, a, b, 0x76, 3, 0xe9, _, _, 0x03, 0xc0, 0x8b, 0x5e, _, 0x8b, 0xf8] =
                &image.code[..site]
            {
                let count = usize::from(u16::from_le_bytes([*a, *b])) + 1;
                let base = usize::from(u16::from_le_bytes([*l, *h]));
                if code.contains_key(&(site - 15)) && code.contains_key(&(site - 7)) {
                    if let Some(entries) = near_table(image, base, count) {
                        targets.entry(site).or_default().extend(entries);
                    }
                }
            }
        }
        // AND BX,2*(2^n-1); JMP CS:[BX+table] selects aligned words.
        if let [0x2e, 0xff, 0xa7, l, h] = call.bytes.as_slice() {
            if let [.., 0x83, 0xe3, mask @ 0..=126] = &image.code[..site] {
                let count = usize::from(*mask) / 2 + 1;
                let base = usize::from(u16::from_le_bytes([*l, *h]));
                if mask & 1 == 0 && count.is_power_of_two() && code.contains_key(&(site - 3)) {
                    if let Some(entries) = near_table(image, base, count) {
                        targets.entry(site).or_default().extend(entries);
                    }
                }
            }
        }
        if call.opcode == Opcode::Call {
            if let Some(entries) = indexed_calls(image, site) {
                targets.entry(site).or_default().extend(entries);
            }
        }
        let [slot @ Op::Mem {
            seg: Reg::CS,
            base: Reg::Absent,
            index: Reg::Absent,
            width: 2,
            ..
        }] = call.ops.as_slice()
        else {
            continue;
        };
        if call.opcode != Opcode::Call {
            continue;
        }
        for (&at, store) in code {
            let [dst, src] = store.ops.as_slice() else {
                continue;
            };
            if store.opcode != Opcode::Mov || dst != slot {
                continue;
            }
            let mut candidates = Vec::new();
            if let Op::Imm(n) = src {
                candidates.push((at, *n));
            } else if matches!(src, Op::Reg(_)) {
                // A conditional selection can skip a replacement LEA.
                // Walk back only through comparisons and short Jcc edges.
                let mut pending = vec![at];
                let mut seen = BTreeSet::new();
                while let Some(next) = pending.pop() {
                    if !seen.insert(next) {
                        continue;
                    }
                    for (&p, i) in code.range(next.saturating_sub(129)..next) {
                        let branch = matches!(i.bytes.as_slice(), [0x70..=0x7f, _]);
                        if p + i.bytes.len() != next && !(branch && i.targets.contains(&next)) {
                            continue;
                        }
                        if branch || i.opcode == Opcode::Cmp {
                            pending.push(p);
                        } else if let [reg, Op::Mem {
                            base: Reg::Absent,
                            index: Reg::Absent,
                            disp,
                            ..
                        }] = i.ops.as_slice()
                        {
                            if i.opcode == Opcode::Lea && reg == src {
                                candidates.push((p, *disp));
                            }
                        }
                    }
                }
            }
            for (start, offset) in candidates {
                let offset = offset as u16 as usize;
                if offset < image.code.len()
                    && image
                        .relocs
                        .range(start.saturating_sub(1)..at + store.bytes.len())
                        .next()
                        .is_none()
                {
                    targets.entry(site).or_default().insert(offset);
                }
            }
        }
    }
    targets
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn driver_switch_preserves_default_and_di_targets() {
        let image = Image {
            code: vec![
                0x3d, 1, 0, 0x76, 3, 0xe9, 16, 0, 0x03, 0xc0, 0x8b, 0x5e, 4, 0x8b, 0xf8, 0x2e,
                0xff, 0xa5, 20, 0, 25, 0, 26, 0, 0xc3, 0xc3, 0xc3,
            ],
            cs: 0,
            ip: 0,
            relocs: BTreeSet::new(),
        };
        let plan = discover::driver(&image, [(0, 0)].into()).unwrap();
        assert_eq!(plan.indirect[&15], [25, 26].into());
        assert!(plan.code.contains_key(&24));
    }

    #[test]
    fn masked_jump_reads_only_selected_words() {
        let image = Image {
            code: vec![
                0x83, 0xe3, 2, 0x2e, 0xff, 0xa7, 8, 0, 12, 0, 13, 0, 0xc3, 0xc3,
            ],
            cs: 0,
            ip: 0,
            relocs: BTreeSet::new(),
        };
        let plan = discover::driver(&image, [(0, 0)].into()).unwrap();
        assert_eq!(plan.indirect[&3], [12, 13].into());
    }

    #[test]
    fn driver_call_table_requires_complete_near_offsets() {
        let mut image = Image {
            code: vec![
                0x83, 0xfb, 1, 0x7f, 15, 0x57, 0x56, 0x1e, 0xb8, 0, 0, 0x8e, 0xd8, 0xd1, 0xe3,
                0x2e, 0xff, 0x97, 22, 0, 0xc3, 0xc3, 20, 0, 21, 0,
            ],
            cs: 0,
            ip: 0,
            relocs: BTreeSet::new(),
        };
        assert_eq!(indexed_calls(&image, 15), Some([20, 21].into()));
        image.relocs.insert(24);
        assert_eq!(indexed_calls(&image, 15), None);
        image.relocs.clear();
        image.code.pop();
        assert_eq!(indexed_calls(&image, 15), None);
    }

    #[test]
    fn conditional_callback_keeps_the_default_lea() {
        let image = Image {
            code: vec![
                0x8d, 14, 23, 0, 0x3c, 1, 0x75, 4, 0x8d, 14, 24, 0, 0x2e, 0x89, 14, 25, 0, 0x2e,
                0xff, 22, 25, 0, 0xc3, 0xc3, 0xc3, 0, 0,
            ],
            cs: 0,
            ip: 0,
            relocs: BTreeSet::new(),
        };
        let plan = discover::driver(&image, [(0, 0)].into()).unwrap();
        assert_eq!(plan.indirect[&17], [23, 24].into());
    }

    #[test]
    fn near_callbacks_follow_assignments_to_the_called_slot() {
        let image = Image {
            code: vec![
                0x8d, 0x0e, 29, 0, 0x2e, 0x89, 0x0e, 32, 0, 0x2e, 0xc7, 6, 32, 0, 30, 0, 0x2e,
                0xc7, 6, 34, 0, 31, 0, 0x2e, 0xff, 0x16, 32, 0, 0xc3, 0xc3, 0xc3, 0xc3, 0, 0, 0, 0,
            ],
            cs: 0,
            ip: 0,
            relocs: BTreeSet::new(),
        };
        let plan = discover::driver(&image, [(0, 0)].into()).unwrap();
        assert_eq!(plan.indirect[&23], [29, 30].into());
        assert!(!plan.code.contains_key(&31));
    }
}
