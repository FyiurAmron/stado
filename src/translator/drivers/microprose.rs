//! MicroProse exports and seven-byte dispatch slots.
use super::*;
pub(crate) fn parse(data: &[u8]) -> Result<Driver, String> {
    let exe = mz::parse(data)?;
    let d = &exe.image.code;
    let header = word(data, 8) * 16;
    if d.len() < 0x32
        || d.len() > 0x10000
        || data.get(header..) != Some(d)
        || word(data, 6) != exe.image.relocs.len()
        || !exe.image.relocs.contains(&0x28)
        || !exe.image.relocs.contains(&0x2a)
        || word(d, 0x28) != 0
        || word(d, 0x2a) * 16 > d.len()
    {
        return Err("unsupported MZ driver directory".into());
    }
    crate::reloc::relocate(&exe.image)?;
    let first = word(d, 0x2e);
    let count = word(d, 0x30);
    let end = 0x32 + 2 * count;
    if count == 0
        || first + count > 256
        || end > d.len()
        || exe.image.relocs.range(0x2b..end).next().is_some()
    {
        return Err("invalid driver export range".into());
    }
    let exports = (0x32..end)
        .step_by(2)
        .map(|p| word(d, p) as u16)
        .collect::<Vec<_>>();
    let data_start = word(d, 0x2a) * 16;
    let code_end = if data_start == 0 { d.len() } else { data_start };
    if exports
        .iter()
        .any(|&ip| !(end..code_end).contains(&usize::from(ip)))
    {
        return Err("driver export outside code".into());
    }
    Ok(Driver {
        file: data.to_vec(),
        header,
        first,
        exports,
        relocs: exe.image.relocs,
        base: 0,
    })
}

#[derive(Clone, Copy)]
pub(crate) struct Table {
    cs: u16,
    start: usize,
    end: usize,
    pub(super) installer: usize,
    pub(super) limit: usize,
}

impl Table {
    pub(super) fn pointer(self, image: &[u8], slot: usize) -> Result<usize, String> {
        let pos = self.start + 7 * slot;
        if pos >= self.end || !matches!(image[pos..pos + 3], [0, 0, 0xea] | [0xe8, _, _]) {
            return Err(format!("invalid driver slot {slot}"));
        }
        Ok(pos + 3)
    }
}

// A relocated segment selects the destination. Check the directory reads,
// slot arithmetic and copy loop, allowing independent loads in either order.
fn installer(decoder: &discover::Decoder, d: &[u8], r: usize) -> Option<(u16, u16, usize, usize)> {
    use crate::image::mem;
    use Op::{Imm, Reg as R};
    use Opcode::*;
    use Reg::*;

    let mov = r.checked_sub(1)?;
    if d.get(mov) != Some(&0xb8) || r + 2 > d.len() {
        return None;
    }
    let [segment, es, x, y, skip, offset, store, repeat] = decoder.sequence(d, mov)?;
    // At most six instructions precede the relocated MOV. Match complete
    // instructions ending there, including either encoding of MOV AX,[disp].
    let (start, slots) = (mov.saturating_sub(6 * 15)..mov).rev().find_map(|start| {
        let load = |i: &Insn| i.is(Mov, &[R(AX), mem(Absent, 0x2e, 2)]);
        let source = |i: &Insn| i.is(Mov, &[R(SI), Imm(0x32)]);
        let [a, b, c, x, y] = decoder.sequence(d, start)?;
        let (slots, index) = if c.is(Imul, &[R(AX), R(AX), Imm(7)])
            && ((load(&a) && source(&b)) || (load(&b) && source(&a)))
        {
            (x, y)
        } else {
            let setup = [a, b, c];
            if !setup.iter().any(load)
                || !setup.iter().any(source)
                || !setup.iter().any(|i| i.is(Mov, &[R(DL), Imm(7)]))
                || !x.is(Mul, &[R(DL)])
            {
                return None;
            }
            let [index] = decoder.sequence(d, y.at + y.bytes.len())?;
            (y, index)
        };
        (index.at + index.bytes.len() == mov
            && index.is(Add, &[R(DI), R(AX)])
            && slots.opcode == Lea)
            .then_some((start, slots))
    })?;
    let loads = [x, y];
    let [R(DI), Op::Mem {
        disp,
        base: Absent,
        index: Absent,
        ..
    }] = slots.ops[..]
    else {
        return None;
    };
    let cs = word(d, r) as u16;
    let end = repeat.at + repeat.bytes.len();
    (segment.is(Mov, &[R(AX), Imm(i64::from(cs))])
        && es.is(Mov, &[R(ES), R(AX)])
        && loads
            .iter()
            .any(|i| i.is(Mov, &[R(CX), mem(Absent, 0x30, 2)]))
        && loads
            .iter()
            .any(|i| i.is(Mov, &[R(AX), mem(Absent, 0x28, 2)]))
        && skip.is(Add, &[R(DI), Imm(3)])
        && offset.opcode == Movsw
        && store.opcode == Stosw
        && repeat.is(Loop, &[Imm(skip.at as i64 - end as i64)]))
    .then_some((cs, disp as u16, start, end))
}

pub(crate) fn table(image: &Image) -> Result<Option<Table>, String> {
    let d = &image.code;
    let mut found = None;
    let decoder = discover::Decoder::new(true)?;
    for &r in &image.relocs {
        let Some((cs, ip, installer, limit)) = installer(&decoder, d, r) else {
            continue;
        };
        let start = discover::linear((cs, ip));
        let mut end = start;
        while end < start + 256 * 7
            && end + 7 <= usize::from(cs) * 16 + 65536
            && matches!(
                d.get(end..end + 7),
                Some([0, 0, 0xea | 0, 0, 0, 0, 0] | [0xe8, _, _, 0, 0, 0, 0])
            )
        {
            end += 7;
        }
        if start == end
            || found.is_some()
            || !image
                .relocs
                .range(installer.saturating_sub(1)..limit)
                .copied()
                .eq([r])
            || image
                .relocs
                .range(start.saturating_sub(1)..end)
                .next()
                .is_some()
        {
            return Err("invalid or ambiguous driver slot table".into());
        }
        found = Some(Table {
            cs,
            start,
            end,
            installer,
            limit,
        });
    }
    Ok(found)
}

pub(crate) fn decode(table: Table, i: &mut Insn, cs: u16) -> Result<(), String> {
    if !(table.start..table.end).contains(&i.at) {
        return Ok(());
    }
    if cs != table.cs {
        return Err(format!(
            "driver slot at {:#x} reached with a CS alias",
            i.at
        ));
    }
    match ((i.at - table.start) % 7, i.bytes.as_slice()) {
        (2, [0xea, 0, 0, 0, 0]) => {
            // The installer rewrites both immediate words, so read them as
            // a single indirect operand at the real CS-relative address.
            i.ops = vec![Op::Mem {
                seg: Reg::CS,
                base: Reg::Absent,
                index: Reg::Absent,
                disp: (i.at + 1 - usize::from(cs) * 16) as i64,
                width: 4,
            }];
        }
        (0, [0xe8, _, _]) => i.fallthrough = false, // return IP names the inline pointer
        _ => return Err(format!("invalid driver slot entry at {:#x}", i.at)),
    }
    Ok(())
}

pub(super) fn bind_slots(
    image: &Image,
    plan: &mut Plan,
    table: Table,
    slots: &BTreeMap<usize, Vec<usize>>,
) -> Result<(), String> {
    let d = &image.code;
    let mut shared = BTreeMap::<usize, BTreeMap<usize, &Vec<usize>>>::new();
    let mut direct = Vec::new();
    for (&at, i) in plan.code.range(table.start..table.end) {
        let slot = (at - table.start) / 7;
        let pointer = table.start + 7 * slot + 3;
        let target = slots
            .get(&pointer)
            .ok_or_else(|| format!("missing --driver for slot {slot} at {at:#x}"))?;
        if i.opcode == Opcode::Call {
            let &[wrapper] = i.targets.as_slice() else {
                return Err(format!("invalid driver wrapper for slot {slot}"));
            };
            shared.entry(wrapper).or_default().insert(pointer, target);
        } else {
            direct.push((at, target));
        }
    }
    for (&at, i) in plan.code.range(..d.len()) {
        if let (
            Opcode::Lcall,
            [Op::Mem {
                seg: Reg::ES,
                base: Reg::Absent,
                index: Reg::Absent,
                disp,
                ..
            }],
        ) = (i.opcode, i.ops.as_slice())
        {
            // Direct slot access: MOV AX,relocated table segment; MOV ES,AX.
            let [.., 0xb8, c, s, 0x8e, 0xc0] = &d[..at] else {
                continue;
            };
            if u16::from_le_bytes([*c, *s]) != table.cs
                || !image.relocs.contains(&(at - 4))
                || !plan.code.contains_key(&(at - 5))
                || !plan.code.contains_key(&(at - 2))
            {
                continue;
            }
            let pointer = discover::linear((table.cs, *disp as u16));
            if let Some(target) = slots.get(&pointer) {
                direct.push((at, target));
            }
        }
    }
    let check = |targets: &[usize], site: usize| {
        let list = targets
            .iter()
            .map(usize::to_string)
            .collect::<Vec<_>>()
            .join(",");
        format!(
            "driver_check((const unsigned[]){{{list}}}, {}, {site});",
            targets.len()
        )
    };
    for (at, targets) in direct {
        let body = original(image, &plan.code[&at])?;
        plan.indirect.entry(at).or_default().extend(targets);
        plan.seams
            .insert(at, format!("{body} {}", check(targets, at)));
    }
    for (wrapper, pointers) in shared {
        let segment = usize::from(table.cs) * 16;
        if wrapper < segment || wrapper >= table.start {
            return Err("invalid driver call wrapper".into());
        }
        let mut saved = None;
        let mut transfers = 0;
        for (&at, i) in plan.code.range(wrapper..table.start) {
            // The wrapper pops the near-call return IP into the displacement
            // of a following CALL/JMP FAR CS:[disp]. This names a slot's
            // inline pointer. The real far return address remains below it.
            if let [0x2e, 0x8f, 6, l, h] = i.bytes.as_slice() {
                let patch = segment + usize::from(u16::from_le_bytes([*l, *h]));
                let dest = patch.saturating_sub(3);
                if dest + 5 > table.start
                    || dest < at + 5
                    || !plan.code.contains_key(&dest)
                    || image
                        .relocs
                        .range(at.saturating_sub(1)..at + 5)
                        .next()
                        .is_some()
                    || image
                        .relocs
                        .range(dest.saturating_sub(1)..dest + 5)
                        .next()
                        .is_some()
                    || [at, dest].iter().any(|site| {
                        plan.cs_at.get(site) != Some(&BTreeSet::from([usize::from(table.cs)]))
                    })
                    || !matches!(d.get(dest..dest + 5), Some([0x2e, 0xff, 0x1e | 0x2e, 0, 0]))
                {
                    return Err(format!("unexpected driver operand patch at {at:#x}"));
                }
                plan.indirect
                    .entry(dest)
                    .or_default()
                    .extend(pointers.values().flat_map(|targets| targets.iter()));
                let mut cases = String::new();
                for (&pointer, targets) in &pointers {
                    writeln!(
                        cases,
                        "case {}: {} break;",
                        pointer - segment,
                        check(targets, dest)
                    )
                    .unwrap();
                }
                plan.seams.insert(at, original(image, i)?);
                let transfer = if d[dest + 2] == 0x1e {
                    "PushWord(sregs[CS]); PushWord(ip);"
                } else {
                    ""
                };
                plan.seams.insert(
                    dest,
                    format!(
                        "uint16_t ptr = GetMemW(CS, ip-2); \
                         uint16_t off = GetMemW(CS, ptr), seg = GetMemW(CS, ptr+2); \
                         {transfer} ip = off; sregs[CS] = seg; \
                         switch (ptr) {{ {cases} default: tpc_trap(\"invalid driver slot pointer\", {dest}); }}"
                    ),
                );
                transfers += 1;
            }
            if let Some([0x8f, 6, a, b, 0x8f, 6, c, e]) = d.get(at..at + 8) {
                let off = u16::from_le_bytes([*a, *b]);
                if off.checked_add(2) == Some(u16::from_le_bytes([*c, *e])) {
                    saved = Some(off);
                }
            }
            if let [0xff, 0x2e, l, h] = i.bytes.as_slice() {
                if saved == Some(u16::from_le_bytes([*l, *h])) {
                    let returns = plan
                        .code
                        .values()
                        .filter(|j| {
                            j.opcode == Opcode::Lcall
                                && j.targets.iter().any(|t| {
                                    plan.code.get(t).is_some_and(|s| s.targets == [wrapper])
                                })
                        })
                        .map(|j| j.at + j.bytes.len());
                    plan.indirect.entry(at).or_default().extend(returns);
                }
            }
        }
        if transfers == 0 {
            return Err("missing driver wrapper transfers".into());
        }
    }
    Ok(())
}
