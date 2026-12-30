//! Recover guarded switch tables and relocated callback destinations.
//! Revisit earlier decisions after discovering new paths into the graph.
use super::{discover, vectors, Image, BIG, EXECUTE, WRITE};
use crate::{Code, Insn, Op, Opcode, Reg, Size};
use std::collections::{BTreeMap, BTreeSet};

struct Guard<'a> {
    code: &'a Code,
    entries: &'a BTreeSet<usize>,
}

impl Guard<'_> {
    /// A comparison cannot bound a jump reached by another path.
    fn before(&self, at: usize) -> Option<&Insn> {
        if self.entries.contains(&at) {
            return None;
        }
        let mut incoming = self
            .code
            .range(at.saturating_sub(15)..at)
            .map(|(_, i)| i)
            .filter(|i| i.fallthrough && i.at + i.bytes.len() == at);
        let prev = incoming.next()?;
        incoming.next().is_none().then_some(prev)
    }

    fn bound(&self, site: usize, index: Reg) -> Option<u32> {
        let mut branch = self.before(site)?;
        let mut checked = index;
        let mut saved = None;
        // A byte or word comparison bounds the low part only. Require the
        // matching zero extension before using the full register as an index.
        match (branch.opcode, branch.ops.as_slice()) {
            (Opcode::And, [Op::Reg(r), Op::Imm(mask)]) if *r == index => {
                checked = low(index, *mask)?;
                branch = self.before(branch.at)?;
            }
            (
                Opcode::Mov,
                [Op::Reg(r), slot @ Op::Mem32 {
                    base: Reg::ESP,
                    index: Reg::Absent,
                    width: 1,
                    ..
                }],
            ) if *r == low(index, 255)? => {
                let clear = self.before(branch.at)?;
                if clear.opcode != Opcode::Xor || clear.ops != [Op::Reg(index), Op::Reg(index)] {
                    return None;
                }
                checked = *r;
                saved = Some(slot);
                branch = self.before(clear.at)?;
            }
            (Opcode::Mov, [Op::Reg(dst), Op::Reg(src)])
                if *dst == low(index, 255)? || *dst == low(index, 65535)? =>
            {
                let clear = self.before(branch.at)?;
                if clear.opcode != Opcode::Xor || clear.ops != [Op::Reg(index), Op::Reg(index)] {
                    return None;
                }
                // Clearing the destination must not destroy the source.
                if *src == *dst
                    || !matches!(
                        src,
                        Reg::AL
                            | Reg::BL
                            | Reg::CL
                            | Reg::DL
                            | Reg::AX
                            | Reg::BX
                            | Reg::CX
                            | Reg::DX
                            | Reg::SI
                            | Reg::DI
                            | Reg::BP
                    )
                {
                    return None;
                }
                checked = *src;
                branch = self.before(clear.at)?;
            }
            _ => {}
        }
        if branch.opcode != Opcode::Ja {
            return None;
        }
        let cmp = self.before(branch.at)?;
        let [Op::Reg(r), Op::Imm(max)] = cmp.ops.as_slice() else {
            return None;
        };
        if cmp.opcode != Opcode::Cmp {
            return None;
        }
        if let Some(slot) = saved {
            let store = self.before(cmp.at)?;
            if store.opcode != Opcode::Mov || store.ops != [slot.clone(), Op::Reg(checked)] {
                return None;
            }
        }
        if *r != checked {
            // MOV index, other; CMP other, max; JA default
            let copy = self.before(cmp.at)?;
            if checked != index
                || copy.opcode != Opcode::Mov
                || copy.ops != [Op::Reg(index), Op::Reg(*r)]
            {
                return None;
            }
        }
        u32::try_from(*max).ok()?.checked_add(1)
    }

    // Watcom sometimes saves index * 4 in a stack slot across calls.
    // Require a matching save and LEA, and either the same index register
    // or a reload of the same original stack slot for the comparison.
    // The slot and target are checked again at the actual transfer.
    fn spilled(&self, cmp: &Insn, index: Reg, slot: &Op) -> Option<()> {
        let source = |at, reg| {
            let mut cursor = at;
            while let Some(prev) = self.before(cursor) {
                if prev.control {
                    break;
                }
                if prev.ops.first() == Some(&Op::Reg(reg)) {
                    if let (
                        Opcode::Mov,
                        [_, src @ (Op::Reg(_)
                        | Op::Mem32 {
                            seg: Reg::SS,
                            base: Reg::ESP,
                            index: Reg::Absent,
                            width: 4,
                            ..
                        })],
                    ) = (prev.opcode, prev.ops.as_slice())
                    {
                        return src.clone();
                    }
                    break;
                }
                cursor = prev.at;
            }
            Op::Reg(reg)
        };
        let mut cursor = cmp.at;
        let mut scaled = None;
        for (_, i) in self.code.range(..cmp.at).rev() {
            if i.at + i.bytes.len() != cursor
                || i.opcode.is_return()
                || matches!(
                    i.opcode,
                    Opcode::Push | Opcode::Pop | Opcode::Leave | Opcode::Enter
                )
                || i.ops.first() == Some(&Op::Reg(Reg::ESP))
            {
                break;
            }
            cursor = i.at;
            if let Some(reg) = scaled {
                if i.ops.first() == Some(&Op::Reg(reg)) {
                    let [_, Op::Mem32 {
                        base: Reg::Absent,
                        index: input,
                        scale: 4,
                        disp: 0,
                        ..
                    }] = i.ops[..]
                    else {
                        return None;
                    };
                    return (i.opcode == Opcode::Lea
                        && (input == index || source(i.at, input) == source(cmp.at, index)))
                    .then_some(());
                }
                if i.control {
                    break;
                }
            } else if i.ops.first() == Some(slot) {
                let [_, Op::Reg(reg)] = i.ops[..] else {
                    return None;
                };
                if i.opcode != Opcode::Mov {
                    return None;
                }
                scaled = Some(reg);
            }
        }
        None
    }

    // LEA r,[index*4] can be scheduled ahead of independent arithmetic.
    // Only skip instructions that write a different full register.
    fn scaled_bound(&self, mut at: usize, base: Reg) -> Option<u32> {
        loop {
            let i = self.before(at)?;
            match (i.opcode, i.ops.as_slice()) {
                (
                    Opcode::Lea,
                    [Op::Reg(dst), Op::Mem32 {
                        base: Reg::Absent,
                        index,
                        scale: 4,
                        disp: 0,
                        ..
                    }],
                ) if *dst == base => return self.bound(i.at, *index),
                // Watcom can spill the scaled index before a call and reload
                // it after checking the original index. The emission pass
                // guards the reloaded byte offset as well as the destination.
                (
                    Opcode::Mov,
                    [Op::Reg(dst), slot @ Op::Mem32 {
                        seg: Reg::SS,
                        base: Reg::ESP,
                        index: Reg::Absent,
                        width: 4,
                        ..
                    }],
                ) if *dst == base => {
                    let branch = self.before(i.at)?;
                    let cmp = self.before(branch.at)?;
                    let [Op::Reg(index), Op::Imm(max)] = cmp.ops[..] else {
                        return None;
                    };
                    if branch.opcode != Opcode::Ja
                        || cmp.opcode != Opcode::Cmp
                        || crate::i386::register(index).is_none()
                    {
                        return None;
                    }
                    self.spilled(cmp, index, slot)?;
                    return u32::try_from(max).ok()?.checked_add(1);
                }
                (
                    Opcode::Mov | Opcode::Add | Opcode::Sub | Opcode::And | Opcode::Lea,
                    [Op::Reg(dst), _],
                ) if *dst != base && crate::i386::register(*dst).is_some() => {}
                _ => return None,
            }
            at = i.at;
        }
    }
}

fn low(reg: Reg, mask: i64) -> Option<Reg> {
    use Reg::*;
    let (byte, word) = match reg {
        EAX => (AL, AX),
        EBX => (BL, BX),
        ECX => (CL, CX),
        EDX => (DL, DX),
        _ => return None,
    };
    match mask {
        255 => Some(byte),
        65535 => Some(word),
        _ => None,
    }
}

fn targets(image: &Image, guard: &Guard, i: &Insn) -> Option<(BTreeSet<usize>, u32)> {
    if i.prefixes.address != Size::Dword
        || i.prefixes.operand != Size::Dword
        || i.opcode == Opcode::Lcall
    {
        return None;
    }
    // A register loaded immediately before the transfer, with no alternate
    // incoming path, also has a statically known destination.
    if let [Op::Reg(reg)] = i.ops[..] {
        let load = guard.before(i.at)?;
        let [Op::Reg(dst), Op::Imm(value)] = load.ops[..] else {
            return None;
        };
        if load.opcode == Opcode::Mov
            && dst == reg
            && crate::i386::register(reg).is_some()
            && image.pointers.get(&(i.at as u32 - 4)) == Some(&(value as u32))
        {
            return Some((BTreeSet::from([value as u32 as usize]), 0));
        }
        return None;
    }
    let [Op::Mem32 {
        seg,
        base,
        index,
        scale,
        disp,
        width: 4,
    }] = i.ops[..]
    else {
        return None;
    };
    if !matches!(seg, Reg::CS | Reg::DS)
        || image
            .pointers
            .get(&((i.at + i.bytes.len()).checked_sub(4)? as u32))
            != Some(&disp)
    {
        return None;
    }
    let count = match (base, index, scale) {
        (Reg::Absent, Reg::Absent, _) => 1,
        (Reg::Absent, _, 4) => guard.bound(i.at, index)?,
        (_, Reg::Absent, _) => guard.scaled_bound(i.at, base)?,
        _ => return None,
    };
    let obj = image.object_at(disp)?;
    if obj.flags & (WRITE | 1) != 1
        || u64::from(disp - obj.base) + u64::from(count) * 4 > u64::from(obj.size)
    {
        return None;
    }
    let dests = (0..count)
        .map(|n| image.pointers.get(&(disp + n * 4)).map(|&pc| pc as usize))
        .collect::<Option<_>>()?;
    Some((dests, count * 4))
}

// As with real-mode far pointers, the compiler may copy pointers through
// arrays, object fields and parameters. Recover the address-taken functions
// from full-width relocations. Verify these roots just like direct callees.
fn callbacks(
    image: &Image,
    code: &Code,
    decoder: &capstone::Capstone,
) -> (BTreeSet<usize>, BTreeSet<usize>) {
    let mut entries = BTreeSet::new();
    let mut handlers = BTreeSet::new();
    for (&source, &dest) in &image.pointers {
        let Some(obj) = image.object_at(dest) else {
            continue;
        };
        if obj.flags & (BIG | EXECUTE) != (BIG | EXECUTE) {
            continue;
        }
        let at = dest as usize;
        if code
            .range(at.saturating_sub(14)..at)
            .any(|(&pc, i)| pc + i.bytes.len() > at)
        {
            continue;
        }
        let data = image.object_at(source).unwrap().flags & EXECUTE == 0;
        let mut local = false;
        if !data {
            let site = source as usize;
            let Some((_, insn)) = code.range(..site).next_back() else {
                continue;
            };
            if !matches!(insn.opcode, Opcode::Mov | Opcode::Push)
                || !matches!(insn.ops.last(), Some(Op::Imm(v)) if *v as u32 == dest)
                || insn.at + insn.bytes.len() != site + 4
            {
                continue;
            }
            local = matches!(
                insn.ops.first(),
                Some(Op::Mem32 {
                    base: Reg::ESP | Reg::EBP,
                    ..
                })
            );
        }
        // Code objects can also contain jump tables and constants. For
        // immediate operands look for a function entry or a local callback.
        let mut bytes = [0; 7];
        let len = image.read(obj, (dest - obj.base) as usize, &mut bytes);
        if bytes[0] == 0x60 && discover::handler(decoder, &bytes[..len]) {
            handlers.insert(at);
        } else if data
            || local
            || code.contains_key(&at)
            || matches!(bytes[0], 0x50..=0x57 | 0x60 | 0xc3 | 0xe8)
            || (bytes[0] == 0xa3
                && dest
                    .checked_add(1)
                    .is_some_and(|addr| image.pointers.contains_key(&addr)))
        {
            entries.insert(at);
        }
    }
    (entries, handlers)
}

// Find relocated callbacks passed in a register at direct call sites.
fn parameters(
    image: &Image,
    guard: &Guard,
    entries: &BTreeSet<usize>,
) -> BTreeMap<(usize, Reg), BTreeSet<usize>> {
    let mut params = BTreeMap::<(usize, Reg), BTreeSet<usize>>::new();
    for call in guard.code.values().filter(|i| i.opcode == Opcode::Call) {
        let [callee] = call.targets[..] else { continue };
        let mut seen = BTreeSet::new();
        let mut at = call.at;
        while let Some(arg) = guard.before(at) {
            if arg.control {
                break;
            }
            at = arg.at;
            let Some(Op::Reg(reg)) = arg.ops.first() else {
                continue;
            };
            if !seen.insert(*reg) || arg.opcode != Opcode::Mov {
                continue;
            }
            let [_, Op::Imm(v)] = arg.ops[..] else {
                continue;
            };
            let dest = v as u32;
            if entries.contains(&(dest as usize))
                && crate::i386::register(*reg).is_some()
                && image.pointers.get(&((arg.at + arg.bytes.len() - 4) as u32)) == Some(&dest)
            {
                params
                    .entry((callee, *reg))
                    .or_default()
                    .insert(dest as usize);
            }
        }
    }
    params
}

// A relocated absolute MOV destination is evidence for a mutable global
// callback. With an immediate source, the displacement precedes its dword.
fn global_store(image: &Image, i: &Insn) -> Option<u32> {
    let [Op::Mem32 {
        seg: Reg::DS,
        base: Reg::Absent,
        index: Reg::Absent,
        disp,
        width: 4,
        ..
    }, src] = &i.ops[..]
    else {
        return None;
    };
    if i.opcode != Opcode::Mov || i.prefixes.address != Size::Dword {
        return None;
    }
    let tail = if matches!(src, Op::Imm(_)) { 8 } else { 4 };
    let field = i.at + i.bytes.len() - tail;
    (image.pointers.get(&(field as u32)) == Some(disp)).then_some(*disp)
}

/// Restrict parameter calls to the incoming values; a register with no
/// recognized source is not a callback. For mutable pointer fields use the
/// conservative set of relocated code pointers and check membership in C.
fn callback_call(
    image: &Image,
    walk: &discover::Walk,
    guard: &Guard,
    i: &Insn,
    stores: &BTreeSet<u32>,
    params: &BTreeMap<(usize, Reg), BTreeSet<usize>>,
) -> Option<BTreeSet<usize>> {
    if i.opcode != Opcode::Call
        || i.prefixes.operand != Size::Dword
        || i.prefixes.address != Size::Dword
        || walk.callbacks.is_empty()
    {
        return None;
    }
    let code = &walk.plan.code;
    let mut source = &i.ops[0];
    let mut at = i.at;
    if let Op::Reg(r) = *source {
        let mut reg = r;
        let mut param = false;
        let mut local = true;
        for (&pc, prev) in code.range(..i.at).rev() {
            if prev.at + prev.bytes.len() != at || prev.opcode.is_return() {
                break;
            }
            local &= guard.before(at).is_some() && !prev.opcode.is_call();
            at = pc;
            if let Some(targets) = params.get(&(pc, reg)) {
                return Some(targets.clone());
            }
            if prev.ops.first() != Some(&Op::Reg(reg))
                || matches!(
                    prev.opcode,
                    Opcode::Push | Opcode::Test | Opcode::Cmp | Opcode::Call
                )
                || (prev.opcode == Opcode::Or && prev.ops[1] == Op::Reg(reg))
            {
                continue;
            }
            match (prev.opcode, prev.ops.as_slice()) {
                (Opcode::Mov, [_, mem @ Op::Mem32 { width: 4, .. }]) if local && !param => {
                    source = mem;
                    break;
                }
                (Opcode::Mov, [_, Op::Reg(src)]) if !param => {
                    reg = *src;
                    param = true;
                }
                _ => return None,
            }
        }
    }
    let Op::Mem32 {
        seg,
        base,
        index,
        disp,
        width: 4,
        ..
    } = *source
    else {
        return None;
    };
    if !matches!(seg, Reg::DS | Reg::SS) || index != Reg::Absent {
        return None;
    }
    if base == Reg::Absent {
        let field = at + code[&at].bytes.len() - 4;
        if image.pointers.get(&(field as u32)) != Some(&disp) {
            return None;
        }
        if !stores.contains(&disp) {
            let target = *image.pointers.get(&disp)? as usize;
            return walk
                .callbacks
                .contains(&target)
                .then(|| BTreeSet::from([target]));
        }
        if image.object_at(disp)?.flags & WRITE == 0 {
            return None;
        }
    }
    Some(walk.callbacks.clone())
}

pub(super) fn expand(image: &Image, walk: &mut discover::Walk) -> Result<(), String> {
    let decoder = discover::decoder()?;
    loop {
        let plan = &walk.plan;
        let mut entries = plan.roots.clone();
        entries.extend(plan.code.values().flat_map(|i| i.targets.iter().copied()));
        let guard = Guard {
            code: &plan.code,
            entries: &entries,
        };
        let mut resolved = BTreeMap::new();
        walk.table_sizes.clear();
        walk.chains.clear();
        (walk.callbacks, walk.handlers) = callbacks(image, &plan.code, &decoder);
        walk.thunks = vectors::thunks(image, &plan.code, &entries)?;
        let stores = plan
            .code
            .values()
            .filter_map(|i| global_store(image, i))
            .collect();
        let params = parameters(image, &guard, &walk.callbacks);
        let mut pending = BTreeSet::new();
        for &pc in walk.calls.iter().chain(&walk.jumps) {
            let at = pc as usize;
            let i = &plan.code[&at];
            if let Some(body) = vectors::chain(i, guard.before(at)) {
                walk.chains.insert(at, body);
                continue;
            }
            if let Some((destinations, size)) = targets(image, &guard, i)
                .or_else(|| callback_call(image, walk, &guard, i, &stores, &params).map(|d| (d, 0)))
            {
                if size != 0 {
                    walk.table_sizes.insert(at, size);
                }
                for &dest in &destinations {
                    if !plan.roots.contains(&dest) {
                        pending.insert(dest as u32);
                    }
                }
                resolved.insert(at, destinations);
            }
        }
        pending.extend(walk.handlers.difference(&plan.roots).map(|&at| at as u32));
        // Re-evaluate the guards after every new edge: a newly reachable
        // branch could enter after the check.
        walk.plan.indirect = resolved;
        if pending.is_empty() {
            return Ok(());
        }
        discover::follow(image, walk, pending.into_iter().collect())?;
    }
}
