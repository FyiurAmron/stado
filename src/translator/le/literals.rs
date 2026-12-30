//! Some assembly loops update the immediate in ADD r32,imm32. Keep that
//! field in guest memory; every opcode and every control edge stays static.
use super::{Image, EXECUTE};
use crate::{i386, Code, Op, Opcode, Plan, Reg, Size};
use std::collections::{BTreeMap, BTreeSet};

fn reader(code: &Code, field: usize) -> Option<(usize, &'static str)> {
    let mut overlap = code
        .range(field.saturating_sub(14)..field + 4)
        .filter(|(&at, i)| at + i.bytes.len() > field);
    let (&at, i) = overlap.next()?;
    if overlap.next().is_some()
        || i.opcode != Opcode::Add
        || i.at + i.bytes.len() != field + 4
        || i.prefixes
            != (crate::Prefixes {
                operand: Size::Dword,
                address: Size::Dword,
                ..Default::default()
            })
    {
        return None;
    }
    let [Op::Reg(reg), Op::Imm(_)] = i.ops[..] else {
        return None;
    };
    if !matches!(
        i.bytes.as_slice(),
        [0x05, _, _, _, _] | [0x81, 0xc0..=0xc7, _, _, _, _]
    ) {
        return None;
    }
    Some((at, i386::register(reg)?))
}

pub(super) fn analyze(
    image: &Image,
    plan: &mut Plan,
    thunks: &BTreeMap<usize, u32>,
) -> Result<usize, String> {
    let mut fields = BTreeSet::new();
    let mut bodies = BTreeMap::new();
    let mut entries = plan.roots.clone();
    entries.extend(plan.code.values().flat_map(|i| i.targets.iter().copied()));
    let overlaps_table = |at: usize, len: usize| {
        thunks.values().any(|&base| {
            let first = base as usize;
            at < first + 3 * 256 && at + len > first
        })
    };
    for load in plan.code.values() {
        // Extender startup saves DS in a word embedded in the code object
        // for its handlers. Accept a relocated, statically addressed data
        // word only when no decoded instruction or pointer uses those bytes.
        if let [Op::Mem32 {
            seg,
            base: Reg::Absent,
            index: Reg::Absent,
            disp,
            width: 2,
            ..
        }, Op::Reg(Reg::DS)] = load.ops[..]
        {
            let Some(obj) = image.object_at(disp) else {
                continue;
            };
            if load.opcode == Opcode::Mov
                && matches!(seg, Reg::ES | Reg::DS)
                && load.prefixes.address == Size::Dword
                && !load.prefixes.lock
                && load.prefixes.repeat == crate::Repeat::None
                && obj.flags & EXECUTE != 0
                && image
                    .pointers
                    .get(&((load.at + load.bytes.len() - 4) as u32))
                    == Some(&disp)
            {
                let at = disp as usize;
                if overlaps_table(at, 2)
                    || obj.size - (disp - obj.base) < 2
                    || plan
                        .code
                        .range(at.saturating_sub(14)..at + 2)
                        .any(|(&pc, i)| pc + i.bytes.len() > at)
                    || image
                        .pointers
                        .range(disp.saturating_sub(3)..=disp.saturating_add(1))
                        .next()
                        .is_some()
                {
                    return Err(format!("overlapping LE selector save at {at:#x}"));
                }
                let seg = crate::operand::segment(seg).unwrap();
                bodies.insert(load.at, format!("pm_save_ds({seg}, {disp:#x}u);"));
            }
        }
        let [Op::Reg(ptr), Op::Imm(value)] = load.ops[..] else {
            continue;
        };
        let field = value as u32;
        let next = load.at + load.bytes.len();
        if load.opcode != Opcode::Mov
            || i386::register(ptr).is_none()
            || entries.contains(&next)
            || image.pointers.get(&((next - 4) as u32)) != Some(&field)
        {
            continue;
        }
        let Some(store) = plan.code.get(&next) else {
            continue;
        };
        let [Op::Mem32 {
            seg: Reg::DS,
            base,
            index: Reg::Absent,
            disp: 0,
            width: 4,
            ..
        }, Op::Reg(src)] = store.ops[..]
        else {
            continue;
        };
        if store.opcode != Opcode::Mov
            || base != ptr
            || store.prefixes.lock
            || store.prefixes.address != Size::Dword
            || store.prefixes.repeat != crate::Repeat::None
        {
            continue;
        }
        let Some(obj) = image.object_at(field) else {
            continue;
        };
        if obj.flags & EXECUTE == 0 {
            continue;
        }
        let error = || format!("unsupported LE code write at {next:#x} to {field:#x}");
        let (at, dst) = reader(&plan.code, field as usize).ok_or_else(error)?;
        if overlaps_table(field as usize, 4)
            || image
                .pointers
                .range(field.saturating_sub(3)..=field + 3)
                .next()
                .is_some()
        {
            return Err(error());
        }
        let ptr = i386::register(ptr).ok_or_else(error)?;
        let src = i386::register(src).ok_or_else(error)?;
        bodies.insert(
            next,
            format!(
                "if (reg32({ptr}) != {field:#x}u) tpc_trap(\"unexpected LE patch address\", pm_eip); \
                 pm_patch({field:#x}u, reg32({src}));"
            ),
        );
        bodies.insert(
            at,
            format!("set32({dst}, add32(reg32({dst}), pm_read(CS, {field:#x}u, 4), 0));"),
        );
        fields.insert(field);
    }
    plan.seams = bodies;
    Ok(fields.len())
}
