//! DOS extender interrupt interfaces. The Watcom int386 helper ends in
//! a RET to one of 256 contiguous INT n; RET stubs. Recognize the complete
//! table and the code that constructs its return address before folding it
//! into a service call. No instruction bytes are interpreted at run time.
use super::{Image, BIG, EXECUTE, WRITE};
use crate::{Code, Insn, Op, Opcode, Reg, Size};
use std::collections::{BTreeMap, BTreeSet};

fn table(image: &Image, base: u32) -> bool {
    let Some(obj) = image.object_at(base) else {
        return false;
    };
    if obj.flags & (BIG | EXECUTE | WRITE) != BIG | EXECUTE {
        return false;
    }
    let mut bytes = [0; 256 * 3];
    if image.read(obj, (base - obj.base) as usize, &mut bytes) != bytes.len() {
        return false;
    }
    bytes
        .chunks_exact(3)
        .enumerate()
        .all(|(n, stub)| stub == [0xcd, n as u8, 0xc3] || (n == 3 && stub == [0xcc, 0x90, 0xc3]))
}

fn thunk(
    image: &Image,
    code: &Code,
    entries: &BTreeSet<usize>,
    scale: &Insn,
) -> Option<(usize, u32)> {
    let [Op::Reg(index), Op::Mem32 {
        base,
        index: second,
        scale: 2,
        disp: 0,
        ..
    }] = scale.ops[..]
    else {
        return None;
    };
    if index != base || index != second || scale.opcode != Opcode::Lea {
        return None;
    }
    let next = |i: &Insn| {
        let at = i.at + i.bytes.len();
        if entries.contains(&at) {
            return None;
        }
        code.get(&at)
    };
    let addr = next(scale)?;
    let [Op::Reg(r), Op::Mem32 {
        base,
        index: Reg::Absent,
        disp,
        ..
    }] = addr.ops[..]
    else {
        return None;
    };
    if addr.opcode != Opcode::Lea
        || base != index
        || crate::i386::register(r).is_none()
        || image
            .pointers
            .get(&((addr.at + addr.bytes.len() - 4) as u32))
            != Some(&disp)
    {
        return None;
    }
    let push = next(addr)?;
    if push.opcode != Opcode::Push
        || push.ops != [Op::Reg(r)]
        || push.prefixes.operand != Size::Dword
    {
        return None;
    }
    let mut i = push;
    let mut saved_ds = false;
    loop {
        i = next(i)?;
        match (i.opcode, i.ops.as_slice()) {
            (Opcode::Mov, [Op::Reg(r), _]) if !matches!(r, Reg::SP | Reg::ESP | Reg::SS) => {}
            (Opcode::Push, [Op::Mem32 { width: 4, .. }]) if !saved_ds => saved_ds = true,
            (Opcode::Pop, [Op::Reg(Reg::DS)]) if saved_ds && i.prefixes.operand == Size::Dword => {
                saved_ds = false
            }
            (Opcode::Ret, []) if !saved_ds && i.bytes == [0xc3] => return Some((i.at, disp)),
            _ => return None,
        }
    }
}

pub(super) fn thunks(
    image: &Image,
    code: &Code,
    entries: &BTreeSet<usize>,
) -> Result<BTreeMap<usize, u32>, String> {
    code.values()
        .filter(|i| i.opcode == Opcode::Lea)
        .filter_map(|i| thunk(image, code, entries, i))
        .map(|(at, base)| {
            if table(image, base) {
                Ok((at, base))
            } else {
                Err(format!("invalid LE interrupt table at {base:#x}"))
            }
        })
        .collect()
}

/// A saved interrupt vector is a 16:32 far pointer. Only accept the
/// PUSHFD; CALL FAR [mem] chaining convention, with a checked native vector.
pub(super) fn chain(i: &Insn, prev: Option<&Insn>) -> Option<String> {
    let [op @ Op::Mem32 { seg, .. }] = i.ops.as_slice() else {
        return None;
    };
    if i.opcode != Opcode::Lcall
        || i.prefixes.address != Size::Dword
        || i.prefixes.operand != Size::Dword
        || i.prefixes.lock
        || i.prefixes.repeat != crate::Repeat::None
        || prev?.opcode != Opcode::Pushfd
    {
        return None;
    }
    Some(format!(
        "pm_chain({}, {});",
        crate::operand::segment(*seg)?,
        crate::operand::address(op)?
    ))
}
