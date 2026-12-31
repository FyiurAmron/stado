//! Microsoft C startup, function pointers and the int86 stack trampoline.
use crate::discover::{linear, Address, Decoder};
use crate::image::mem;
use crate::{Code, Image, Insn, Op, Opcode, Reg};
use std::collections::{BTreeMap, BTreeSet};
use Op::{Imm, Reg as R};

fn word(d: &[u8], at: usize) -> Option<u16> {
    Some(u16::from_le_bytes(d.get(at..at + 2)?.try_into().ok()?))
}

pub(crate) mod crt;

// MOV DI,DGROUP; MOV SI,[2]; SUB SI,DI; ...; CLI; MOV SS,DI.
pub(crate) fn dgroup(image: &Image) -> Option<usize> {
    use Reg::*;
    let d = &image.code;
    let decoder = Decoder::new(false).ok()?;
    image.relocs.iter().find_map(|&p| {
        if *d.get(p.checked_sub(1)?)? != 0xbf || d.get(p + 17) != Some(&0xfa) {
            return None;
        }
        let [limit, size, check] = decoder.sequence(d, p + 2)?;
        let stack = decoder.decode(d, p + 18)?;
        (limit.is(Opcode::Mov, &[R(SI), mem(Absent, 2, 2)])
            && size.is(Opcode::Sub, &[R(SI), R(DI)])
            && check.opcode == Opcode::Cmp
            && matches!(check.ops[..], [R(SI), Imm(_)])
            && stack.is(Opcode::Mov, &[R(SS), R(DI)]))
        .then_some(linear((word(d, p)?, 0)))
    })
}

// Microsoft int86 calls a far pointer in the local stack frame. Work back
// from the call through the register imports, then check how the pointer
// is constructed and where the ordinary (non-disk) stub rejoins the path.
pub(crate) fn int86(image: &Image, code: &Code, call: &Insn) -> bool {
    use Opcode::*;
    use Reg::*;
    if !call.is(Lcall, &[mem(BP, -14, 4)]) {
        return false;
    }
    let mut at = call.at;
    let mut prior = code.range(..at).rev();
    let mut take = |op, args: &[Op]| {
        let Some((_, i)) = prior.next() else {
            return false;
        };
        let ok = i.at + i.bytes.len() == at && i.is(op, args);
        at = i.at;
        ok
    };
    if !take(Push, &[R(BP)]) {
        return false;
    }
    for (n, reg) in [AX, BX, CX, DX, SI, DI].into_iter().enumerate().rev() {
        if !take(Mov, &[R(reg), mem(DI, 2 * n as i64, 2)]) {
            return false;
        }
    }
    if !take(Mov, &[R(DI), mem(BP, 8, 2)])
        || !take(Mov, &[mem(BP, -14, 2), R(AX)])
        || !take(Lea, &[R(AX), mem(BP, -10, 2)])
        || !take(Mov, &[mem(BP, -12, 2), R(SS)])
    {
        return false;
    }
    // Both disk interrupts use the alternate return sequence. Runtime
    // checks revalidate the actual pointer, INT, vector and RETF in SS.
    let Some(frame) = at.checked_sub(44) else {
        return false;
    };
    let start = frame + 8;
    let has = |p, op, args: &[Op]| code.get(&p).is_some_and(|i| i.is(op, args));
    let jumps = |p, op, target| {
        code.get(&p)
            .is_some_and(|i| i.opcode == op && i.targets == [target])
    };
    has(frame, Push, &[R(BP)])
        && has(frame + 1, Mov, &[R(BP), R(SP)])
        && has(frame + 3, Push, &[R(SI)])
        && has(frame + 4, Push, &[R(DI)])
        && has(frame + 5, Sub, &[R(SP), Imm(10)])
        && has(start, Mov, &[mem(BP, -10, 1), Imm(0xcd)])
        && has(start + 4, Mov, &[R(AX), mem(BP, 6, 2)])
        && has(start + 7, Mov, &[mem(BP, -9, 1), R(AL)])
        && [0x25, 0x26].into_iter().enumerate().all(|(n, vector)| {
            let p = start + 10 + 4 * n;
            has(p, Cmp, &[R(AL), Imm(vector)]) && jumps(p + 2, Je, start + 24)
        })
        && has(start + 18, Mov, &[mem(BP, -8, 1), Imm(0xcb)])
        && jumps(start + 22, Jmp, at)
        && has(start + 24, Mov, &[mem(BP, -6, 1), Imm(0xcb)])
        && [0, 1].into_iter().all(|n| {
            has(
                start + 28 + n * 4,
                Mov,
                &[mem(BP, -7 - n as i64, 1), Imm(0x44)],
            )
        })
        && image
            .relocs
            .range(frame.saturating_sub(1)..call.at + call.bytes.len())
            .next()
            .is_none()
}

fn callback_loop(code: &Code, call: &Insn) -> Option<usize> {
    use Opcode::*;
    use Reg::*;
    if !call.is(Lcall, &[mem(DI, 0, 4)]) {
        return None;
    }
    let start = call.at.checked_sub(14)?;
    let done = code.get(&(start + 2))?;
    let skip = code.get(&(call.at - 2))?;
    (code.get(&start)?.is(Cmp, &[R(SI), R(DI)])
        && done.opcode == Jae
        && done.targets == [call.at + 4]
        && code.get(&(start + 4))?.is(Sub, &[R(DI), Imm(4)])
        && code.get(&(start + 7))?.is(Mov, &[R(AX), mem(DI, 0, 2)])
        && code.get(&(start + 9))?.is(Or, &[R(AX), mem(DI, 2, 2)])
        && skip.opcode == Je
        && skip.targets == [start])
    .then_some(start)
}

type Edges = BTreeMap<usize, BTreeSet<Address>>;

// A large-model function accesses its first argument at BP+6. Trace the
// pushes before direct calls to this function, including near calls with
// PUSH CS. A relocated DX:AX passed to a different function is unrelated.
fn argument(image: &Image, code: &Code, call: &Insn, disp: i64) -> Option<Address> {
    let mut pos = call.at;
    if call.opcode == Opcode::Call {
        pos = pos.checked_sub(1)?;
        if code.get(&pos)?.bytes != [0x0e] {
            return None;
        }
    }
    let mut skip = disp.checked_sub(6)?;
    let mut prior = code.range(..pos).rev();
    while skip > 0 {
        let (&start, i) = prior.next()?;
        if start + i.bytes.len() != pos
            || i.control
            || i.ops.contains(&Op::Reg(Reg::SP))
            || matches!(
                i.opcode,
                Opcode::Pop | Opcode::Pushf | Opcode::Pushaw | Opcode::Pushal
            )
        {
            return None;
        }
        if i.opcode == Opcode::Push {
            skip -= 2;
        }
        pos = start;
    }
    let [.., 0xb8, a, b, 0xba, c, e, 0x52, 0x50] = &image.code[..pos] else {
        return None;
    };
    (skip == 0
        && [8, 5, 2, 1].iter().all(|n| code.contains_key(&(pos - n)))
        && image.relocs.range(pos - 8..pos).copied().eq([pos - 4]))
    .then_some((u16::from_le_bytes([*c, *e]), u16::from_le_bytes([*a, *b])))
}

pub(crate) fn callbacks(
    image: &Image,
    ds: usize,
    code: &Code,
    visited: &BTreeSet<Address>,
    out: &mut Edges,
) {
    let d = &image.code;
    for (&at, i) in code {
        match (i.opcode, i.ops.as_slice()) {
            (Opcode::Jmp, _) if matches!(i.bytes[..], [0x2e, 0xff, 0xa7, _, _]) => {
                let disp = word(d, at + 3).unwrap();
                for &(cs, ip) in visited.iter().filter(|&&a| linear(a) == at) {
                    let p = linear((cs, disp));
                    let n = match &d[..at] {
                        [.., 0x3d, n, 0, 0x77, _, 0xd1, 0xe0, 0x93]
                            if ip.checked_add(5) == Some(disp) =>
                        {
                            usize::from(*n) + 1
                        }
                        _ if crt::selector(code, linear((cs, 0)), at)
                            == Some(crt::Selector::Printf)
                            && d.get(p + 16..p + 19) == Some(&[0x55, 0x8b, 0xec]) =>
                        {
                            8
                        }
                        _ => continue,
                    };
                    if p + 2 * n <= d.len()
                        && image
                            .relocs
                            .range(p.saturating_sub(1)..p + 2 * n)
                            .next()
                            .is_none()
                    {
                        for k in 0..n {
                            out.entry(at)
                                .or_default()
                                .insert((cs, word(d, p + 2 * k).unwrap()));
                        }
                    }
                }
            }
            (
                Opcode::Lcall | Opcode::Ljmp,
                [Op::Mem {
                    seg: Reg::DS | Reg::SS,
                    base: Reg::Absent,
                    index: Reg::Absent,
                    disp,
                    ..
                }],
            ) => {
                let slot = *disp as u16;
                let p = ds + usize::from(slot);
                if image.relocs.contains(&(p + 2)) {
                    if let (Some(ip), Some(cs)) = (word(d, p), word(d, p + 2)) {
                        out.entry(at).or_default().insert((cs, ip));
                    }
                }
                // _setargv saves the return address outside a stack it rebuilds.
                if i.opcode == Opcode::Ljmp {
                    let [a, b] = slot.to_le_bytes();
                    let [c, e] = slot.wrapping_add(2).to_le_bytes();
                    for &(seg, ip) in visited {
                        let Some(j) = code.get(&linear((seg, ip))) else {
                            continue;
                        };
                        if (j.opcode == Opcode::Lcall
                            || (j.opcode == Opcode::Call && d[..j.at].ends_with(&[0x0e])))
                            && j.targets.iter().any(|&target| {
                                d.get(target..target + 8) == Some(&[0x8f, 6, a, b, 0x8f, 6, c, e])
                            })
                        {
                            let ret = ip.wrapping_add(j.bytes.len() as u16);
                            out.entry(at).or_default().insert((seg, ret));
                        }
                    }
                }
            }
            (
                Opcode::Lcall,
                [Op::Mem {
                    seg: Reg::SS,
                    base: Reg::BP,
                    index: Reg::Absent,
                    disp,
                    ..
                }],
            ) if *disp >= 6 => {
                let mut next = at;
                for (&entry, j) in code.range(..at).rev() {
                    if entry + j.bytes.len() != next || !j.fallthrough {
                        break;
                    }
                    next = entry;
                    if !d[entry..].starts_with(&[0x55, 0x8b, 0xec]) {
                        continue;
                    }
                    for caller in code
                        .values()
                        .filter(|k| k.opcode.is_call() && k.targets == [entry])
                    {
                        if let Some(dest) = argument(image, code, caller, *disp) {
                            out.entry(at).or_default().insert(dest);
                        }
                    }
                    break;
                }
            }
            (
                Opcode::Call,
                [Op::Mem {
                    seg: Reg::DS,
                    base: Reg::Absent,
                    disp,
                    ..
                }],
            ) if d[..at].ends_with(&[0x0e]) => {
                // PUSH CS; CALL [exit]. The initial offset is replaced on
                // the startup error path by MOV SS:[exit],imm16.
                let slot = *disp as u16;
                let [a, b] = slot.to_le_bytes();
                if let [.., 0x36, 0xc7, 6, c, e, _, _, 0x50, 0x9a, _, _, l, h, 0x9a, _, _, m, n, 0xb8, _, _, 0x50, 0x0e] =
                    &d[..at]
                {
                    if [a, b] == [*c, *e]
                        && (l, h) == (m, n)
                        && image.relocs.contains(&(at - 7))
                        && image.relocs.contains(&(at - 12))
                    {
                        let seg = u16::from_le_bytes([*l, *h]);
                        for ip in [word(d, ds + usize::from(slot)), word(d, at - 18)]
                            .into_iter()
                            .flatten()
                        {
                            out.entry(at).or_default().insert((seg, ip));
                        }
                    }
                }
            }
            (Opcode::Lcall, _) => {
                // CRT initializer/terminator walker. SI..DI bounds an array
                // of far callbacks; null entries are skipped by the guest.
                let Some(entry) = callback_loop(code, i) else {
                    continue;
                };
                for j in code
                    .values()
                    .filter(|j| j.opcode == Opcode::Call && j.targets == [entry])
                {
                    if let [.., 0xbe, a, b, 0xbf, c, e] = &d[..j.at] {
                        let start = ds + usize::from(u16::from_le_bytes([*a, *b]));
                        let end = ds + usize::from(u16::from_le_bytes([*c, *e]));
                        if start > end || end > d.len() || (end - start) % 4 != 0 {
                            continue;
                        }
                        for p in (start..end).step_by(4) {
                            if image.relocs.contains(&(p + 2)) {
                                if let (Some(ip), Some(cs)) = (word(d, p), word(d, p + 2)) {
                                    out.entry(at).or_default().insert((cs, ip));
                                }
                            }
                        }
                    }
                }
            }
            _ => {}
        }
    }
}

// Optional hooks: require the actual skip branch, initialized sentinel and
// no fixup or direct store to the slot. Keep the indirect transfer itself.
pub(crate) fn empty_hook(image: &Image, plan: &crate::Plan, i: &Insn) -> bool {
    let code = &plan.code;
    let limit = plan
        .link
        .as_ref()
        .map_or(image.code.len(), |link| link.resident);
    if i.at >= limit
        || plan.roots.contains(&i.at)
        || code.values().any(|j| j.targets.contains(&i.at))
    {
        return false;
    }
    let Some(ds) = dgroup(image) else {
        return false;
    };
    let [Op::Mem {
        seg: Reg::DS | Reg::SS,
        base: Reg::Absent,
        index: Reg::Absent,
        disp,
        width: 4,
    }] = i.ops.as_slice()
    else {
        return false;
    };
    let slot = *disp as u16;
    let p = ds + usize::from(slot);
    if slot > 0xfffc || p+4 > limit || image.relocs.range(p.saturating_sub(1)..p+4).next().is_some() ||
        code.values().any(|j| matches!(j.ops.first(), Some(Op::Mem {
            seg: Reg::DS | Reg::SS, base: Reg::Absent, index: Reg::Absent, disp, width
        }) if (*disp as u16).wrapping_sub(slot) < 4 || slot.wrapping_sub(*disp as u16) < u16::from(*width))
            && !matches!(j.opcode, Opcode::Cmp | Opcode::Lcall | Opcode::Ljmp)) {
        return false;
    }
    let d = &image.code;
    let at = i.at;
    let [l, h] = slot.to_le_bytes();
    let before = |back| at.checked_sub(back).and_then(|pos| code.get(&pos));
    let has = |back, opcode, args: &[Op]| before(back).is_some_and(|j| j.is(opcode, args));
    // Absolute MOV and ModR/M displacements can differ in sign extension.
    let read = |back, opcode, reg, address| {
        before(back).is_some_and(|j| {
            let [_, Op::Mem { disp, .. }] = j.ops[..] else {
                return false;
            };
            disp as u16 == address && j.is(opcode, &[R(reg), mem(Reg::Absent, disp, 2)])
        })
    };
    if i.opcode == Opcode::Ljmp {
        // The sentinel is -1. INC sets ZF, skipping the far transfer by
        // returning zero through the ordinary exit path.
        use Opcode::*;
        use Reg::*;
        return i.bytes == [0xff, 0x2e, l, h]
            && d.get(p..p + 4) == Some(&[0xff; 4])
            && read(13, Mov, AX, slot)
            && has(10, Inc, &[R(AX)])
            && before(9).is_some_and(|j| j.opcode == Jne && j.targets == [at - 2])
            && has(7, Xor, &[R(AX), R(AX)])
            && before(5).is_some_and(|j| j.opcode == Jmp && j.targets.len() == 1)
            && has(2, Push, &[R(DX)])
            && has(1, Push, &[R(CX)]);
    }
    let [a, b] = slot.wrapping_add(2).to_le_bytes();
    if i.opcode != Opcode::Lcall || d.get(p..p + 4) != Some(&[0; 4]) {
        return false;
    }
    if i.bytes == [0xff, 0x1e, l, h]
        && d[..at].ends_with(&[0x83, 0x3e, a, b, 0, 0x74, 4])
        && code.contains_key(&(at - 7))
        && code.contains_key(&(at - 2))
    {
        return true;
    }
    // Test both halves of a far pointer in BP. MOV BP,AX preserves ZF.
    // An entry into the middle of the guard would bypass the null check.
    if i.bytes == [0xff, 0x1e, l, h]
        && read(12, Opcode::Mov, Reg::BP, slot)
        && read(8, Opcode::Or, Reg::BP, slot + 2)
        && has(4, Opcode::Mov, &[R(Reg::BP), R(Reg::AX)])
        && before(2).is_some_and(|j| j.opcode == Opcode::Je && j.targets == [at + 4])
        && image
            .relocs
            .range(at.saturating_sub(13)..at + 4)
            .next()
            .is_none()
    {
        let inside = at - 11..at;
        return plan.roots.range(inside.clone()).next().is_none()
            && !code
                .values()
                .flat_map(|j| &j.targets)
                .any(|p| inside.contains(p));
    }
    // Both calls inside the JCXZ region use the same unlinked hook.
    code.range(at.saturating_sub(48)..at).any(|(&start, j)| {
        j.bytes == [0xe3, 0x2e]
            && d[..start].ends_with(&[0x8b, 0x0e, a, b])
            && code.contains_key(&(start - 4))
            && d.get(start + 19..start + 24) == Some(&[0x36, 0xff, 0x1e, l, h])
            && d.get(start + 41..start + 46) == Some(&[0x36, 0xff, 0x1e, l, h])
            && (at == start + 19 || at == start + 41)
    }) || (i.bytes == [0xff, 0x1e, l, h]
        && d[..at].ends_with(&[0x8b, 0x0e, a, b, 0xe3, 7, 0xbb, 2, 0])
        && code.contains_key(&(at - 9))
        && code.contains_key(&(at - 5)))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::discover::discover;

    fn image(bytes: &[u8]) -> Image {
        let mut code = bytes.to_vec();
        code.resize(0x50, 0);
        code.extend([0xbf, 8, 0, 0x8b, 0x36, 2, 0, 0x29, 0xfe, 0x83, 0xfe, 5]);
        code.resize(0x62, 0);
        code.extend([0xfa, 0x8e, 0xd7]);
        code.resize(0x90, 0);
        Image {
            code,
            cs: 0,
            ip: 0,
            relocs: BTreeSet::from([0x51]),
        }
    }

    #[test]
    fn optional_near_hook_uses_the_loaded_pointer() {
        let mut img = image(&[0xb9, 0x40, 0, 0x8b, 0x0e, 4, 0, 0xe3, 2, 0xff, 0xd1, 0xc3]);
        let plan = discover(&img).unwrap();
        assert_eq!(plan.guarded.get(&7), Some(&true));
        assert!(!plan.code.contains_key(&9));
        img.code[0x84] = 0x40;
        img.code[0x40] = 0xc3;
        let plan = discover(&img).unwrap();
        assert!(!plan.guarded.contains_key(&7));
        assert!(plan.code.contains_key(&9));
    }

    #[test]
    fn callback_argument_belongs_to_the_actual_callee() {
        let mut img = image(&[
            0xb8, 0x20, 0, 0xba, 1, 0, 0x52, 0x50, 0x53, 0x0e, 0xe8, 0x13, 0, 0xb8, 0x21, 0, 0xba,
            1, 0, 0x52, 0x50, 0xc3,
        ]);
        img.relocs.extend([4, 17]);
        img.code[0x20..0x28].copy_from_slice(&[0x55, 0x8b, 0xec, 0xff, 0x5e, 8, 0x5d, 0xcb]);
        img.code[0x30..0x32].fill(0xcb);
        let plan = discover(&img).unwrap();
        assert_eq!(plan.indirect[&0x23], BTreeSet::from([0x30]));
        assert!(!plan.code.contains_key(&0x31));
        assert_eq!(argument(&img, &plan.code, &plan.code[&10], 6), None);
        img.relocs.remove(&4);
        assert_eq!(argument(&img, &plan.code, &plan.code[&10], 8), None);
    }

    #[test]
    fn unlinked_hook_requires_guard_and_unchanged_null_pointer() {
        let mut img = image(&[0x83, 0x3e, 6, 0, 0, 0x74, 4, 0xff, 0x1e, 4, 0, 0xc3]);
        let mut plan = discover(&img).unwrap();
        assert!(empty_hook(&img, &plan, &plan.code[&7]));
        plan.roots.insert(7);
        assert!(!empty_hook(&img, &plan, &plan.code[&7]));
        plan.roots.remove(&7);
        img.code[0x86] = 1;
        assert!(!empty_hook(&img, &plan, &plan.code[&7]));
        img.code[0x86] = 0;
        img.code[5] = 0x75;
        assert!(!empty_hook(&img, &plan, &plan.code[&7]));
        img.code[5] = 0x74;
        img.code[11..15].copy_from_slice(&[0xa3, 3, 0, 0xc3]);
        let plan = discover(&img).unwrap();
        assert!(!empty_hook(&img, &plan, &plan.code[&7]));
    }

    #[test]
    fn both_words_of_the_guarded_pointer_must_match() {
        let mut img = image(&[
            0x8b, 0x2e, 4, 0, 0x0b, 0x2e, 6, 0, 0x89, 0xc5, 0x74, 4, 0xff, 0x1e, 4, 0, 0xcb,
        ]);
        let mut plan = discover(&img).unwrap();
        assert!(empty_hook(&img, &plan, &plan.code[&12]));
        plan.roots.insert(8);
        assert!(!empty_hook(&img, &plan, &plan.code[&12]));
        plan.roots.remove(&8);
        img.code[6] = 8;
        let plan = discover(&img).unwrap();
        assert!(!empty_hook(&img, &plan, &plan.code[&12]));
    }
}
