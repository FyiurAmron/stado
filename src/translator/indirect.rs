//! Static dispatch evidence in DOS programs. Keep candidate sets per
//! consumer; never scan arbitrary words for plausible entry points.
use crate::{Code, Image, Insn, Op, Opcode, Reg};
use std::collections::{BTreeMap, BTreeSet};

type Set = BTreeSet<usize>;
type Edges = BTreeMap<usize, Set>;

fn word(bytes: &[u8], at: usize) -> Option<usize> {
    Some(u16::from_le_bytes(bytes.get(at..at + 2)?.try_into().ok()?) as usize)
}

fn before(code: &Code, at: usize, n: usize) -> impl Iterator<Item = &Insn> {
    code.range(at.saturating_sub(n)..at).rev().map(|(_, i)| i)
}

// Discovery can still be pruning speculative roots with invalid direct edges.
fn target_starts_with(d: &[u8], i: &Insn, pattern: &[u8]) -> bool {
    i.targets
        .iter()
        .any(|&t| d.get(t..).is_some_and(|s| s.starts_with(pattern)))
}

fn load(i: &Insn, reg: Reg) -> Option<usize> {
    match i.ops.as_slice() {
        [Op::Reg(r), Op::Imm(v)] if *r == reg && i.opcode == Opcode::Mov => {
            Some(*v as u16 as usize)
        }
        _ => None,
    }
}

fn targets(d: &[u8], cs: usize, start: usize, stride: usize, count: usize) -> Set {
    (0..count)
        .filter_map(|n| word(d, start + n * stride))
        .filter(|&v| v != 0 && cs + v < d.len())
        .map(|v| cs + v)
        .collect()
}

// COMMAND option scanner: DB key; DW handler; ...; DB 0. The assembler
// expression scanner has the same layout but adds the table base to each
// signed displacement (mov bx,cs:[bx-2]; add bx,cx).
fn keyed(d: &[u8], cs: usize, start: usize, relative: bool) -> Set {
    let mut out = Set::new();
    for p in (start..d.len()).step_by(3).take(257) {
        if d[p] == 0 {
            return out;
        }
        let Some(v) = word(d, p + 1) else { break };
        let off = if relative {
            (start - cs + v) & 0xffff
        } else {
            v
        };
        if cs + off >= d.len() {
            break;
        }
        out.insert(cs + off);
    }
    Set::new()
}

fn records(code: &Code, d: &[u8], cs: usize, site: usize, field: usize) -> Set {
    let mut out = Set::new();
    for i in before(code, site, 48) {
        let Some(off) = load(i, Reg::BX) else {
            continue;
        };
        let start = cs + off;
        let after = i.at + i.bytes.len();
        if d[after..].starts_with(&[0x2e, 0x8a, 7, 0x0a, 0xc0]) {
            out.extend(keyed(d, cs, start, false));
        }
        // DB count,stride followed by (key,handler[,second handler]).
        // Multiple searches may branch to a common call site.
        if after > site
            || !code
                .range(after..site)
                .any(|(_, j)| target_starts_with(d, j, &[0x2e, 0x8a, 0x0f, 0x32, 0xed, 0x43]))
        {
            continue;
        }
        if let Some(&[count, width]) = d.get(start..start + 2) {
            if matches!(width, 3 | 5)
                && field + 2 <= width as usize
                && start + 2 + count as usize * width as usize <= d.len()
            {
                out.extend(targets(
                    d,
                    cs,
                    start + 2 + field,
                    width as usize,
                    count as usize,
                ));
            }
        }
    }
    out
}

// Builtins: mov ax,cs:[bx+table+2]; jmp cs:[bx+table]. The procedure
// offsets point forward into the local handler group. Stop at the first
// handler or a nonlocal word (the following payload pool), whichever
// comes first. Keep each payload paired with its own handler.
fn builtins(d: &[u8], cs: usize, i: &Insn) -> Option<Vec<(usize, usize)>> {
    let [0x2e, 0xff, 0xa7, a, b] = i.bytes.as_slice() else {
        return None;
    };
    let start = cs + u16::from_le_bytes([*a, *b]) as usize;
    let [.., 0x2e, 0x8b, 0x87, x, y] = &d[..i.at] else {
        return None;
    };
    if cs + u16::from_le_bytes([*x, *y]) as usize != start + 2 {
        return None;
    }
    let mut limit = start + 256 * 4;
    let mut rows = Vec::new();
    for p in (start..d.len()).step_by(4) {
        if p + 4 > limit {
            break;
        }
        let t = cs + word(d, p)?;
        if t < p + 4 || t >= d.len() || t - start > 0x1000 {
            break;
        }
        limit = limit.min(t);
        rows.push((t, word(d, p + 2)?));
    }
    Some(rows)
}

// Graphics libraries scale the video mode once and index a table after each
// routine's last instruction. The bound is elsewhere, but every handler
// precedes the table, and the opcodes of the next routine are larger offsets.
// Unsupported modes can have a zero entry.
fn trailing(d: &[u8], prior: &[u8], start: usize, disp: usize) -> usize {
    if !matches!(
        prior,
        [.., 0x8b, 0x1e | 0x36, _, _] | [.., 0x8b, 0xd8] | [.., 0x8b, 0xd8, 0xd1, 0xe3]
    ) {
        return 0;
    }
    (0..128)
        .take_while(|n| {
            word(d, start + 2 * n).is_some_and(|v| v == 0 || (v < disp && disp - v <= 0x2000))
        })
        .count()
}

fn indexed(
    code: &Code,
    incoming: &Edges,
    d: &[u8],
    cs: usize,
    i: &Insn,
    reg: Reg,
    disp: usize,
) -> Set {
    let at = i.at;
    let end = at + i.bytes.len();
    let prior = &d[at.saturating_sub(80)..at];
    let mut start = cs + disp;
    if reg == Reg::BX {
        if let [.., 0x83, 0xfb, n @ 0..=127, 0x77, _, 0xd1, 0xe3] = prior {
            return targets(d, cs, start, 2, usize::from(*n) + 1);
        }
        // Linear search over keys followed by the same number of handlers.
        if let [.., 0xb9, n, 0, 0xbb, l, h, 0x2e, 0x8b, 7, 0x3b, 0x46, _, 0x74, 7, 0x83, 0xc3, 2, 0xe2, 0xf3, 0xeb, _] =
            prior
        {
            if disp == 2 * usize::from(*n) {
                return targets(
                    d,
                    cs,
                    cs + usize::from(u16::from_le_bytes([*l, *h])) + disp,
                    2,
                    usize::from(*n),
                );
            }
        }
        // The same search with a near jump to the default case.
        if let [.., 0xb9, n, 0, 0xbb, l, h, 0x2e, 0x8b, 7, 0x3b, 0x46, _, 0x74, 8, 0x83, 0xc3, 2, 0xe2, 0xf3, 0xe9, _, _] =
            prior
        {
            if disp == 2 * usize::from(*n) {
                return targets(
                    d,
                    cs,
                    cs + usize::from(u16::from_le_bytes([*l, *h])) + disp,
                    2,
                    usize::from(*n),
                );
            }
        }
        // Microsoft C: CMP AX,max; JBE scale; JMP default; ADD AX,AX; XCHG BX,AX.
        if let [.., 0x3d, l, h, 0x76, 3, 0xe9, _, _, 3, 0xc0, 0x93]
        | [.., 0x3d, l, h, 0x77, _, 3, 0xc0, 0x93] = prior
        {
            let count = usize::from(u16::from_le_bytes([*l, *h])) + 1;
            if disp + count * 2 <= 65536 && start + count * 2 <= d.len() {
                return targets(d, cs, start, 2, count);
            }
        }
        // Borland C++ 3 scales with ADD BX,BX.
        if let [.., 0x83, 0xfb, n @ 0..=127, 0x77, _, 3, 0xdb]
        | [.., 0x83, 0xfb, n @ 0..=127, 0x76, 3, 0xe9, _, _, 3, 0xdb] = prior
        {
            return targets(d, cs, start, 2, usize::from(*n) + 1);
        }
        // Borland switch: CMP BX,max; JBE scale; JMP default; SHL BX,1.
        if let [.., 0x83, 0xfb, n @ 0..=127, 0x76, 3, 0xe9, _, _, 0xd1, 0xe3] = prior {
            return targets(d, cs, start, 2, usize::from(*n) + 1);
        }
    }
    if reg == Reg::Absent {
        return targets(d, cs, start, 2, 1);
    }
    if reg == Reg::BX && matches!(disp, 1 | 3) {
        return records(code, d, cs, at, disp);
    }
    if disp == 0 && prior.ends_with(&[0x03, 0xd8, 0x2e, 0x8b, 0x57, 2, 0x87, 0xf7]) {
        // AX scaled by four: an operation and its instruction encoding.
        // A second MOV BX,table jumps past the fallthrough MOV to share
        // the indexer. Keep both definitions even if discovered separately.
        let mut out = Set::new();
        let mut bases = Set::new();
        if let [.., 0xa0, _, _, 0x32, 0xe4, 0xd1, 0xe0, 0xd1, 0xe0, 0x03, 0xd8, 0x2e, 0x8b, 0x57, 2, 0x87, 0xf7] =
            prior
        {
            let join = at - 17;
            let definition = |end: usize| {
                before(code, end, 3)
                    .next()
                    .filter(|j| j.at + j.bytes.len() == end)
                    .and_then(|j| load(j, Reg::BX))
            };
            bases.extend(definition(join));
            for &branch in incoming.get(&join).into_iter().flatten() {
                if code[&branch].opcode == Opcode::Jmp {
                    bases.extend(definition(branch));
                }
            }
        }
        for base in bases {
            start = cs + base;
            if let Some(first) = word(d, start) {
                let size = first.saturating_sub(base);
                if size <= 256 && size % 4 == 0 {
                    out.extend(targets(d, cs, start, 4, size / 4));
                }
            }
        }
        return out;
    }
    if let Some(rows) = builtins(d, cs, i) {
        return rows.into_iter().map(|(t, _)| t).collect();
    }
    let count = if prior.ends_with(&[0x83, 0xe3, 0x7e]) {
        // Assembler opcode numbers, followed by a different offset pool.
        (0..64)
            .take_while(|n| word(d, start + 2 * n).is_some_and(|v| v < disp && disp - v <= 0x800))
            .count()
    } else if prior.ends_with(&[0x43, 0x43]) && start > end {
        // Two handlers per operation. Unimplemented slots are zero.
        32
    } else if prior.ends_with(&[0x03, 0xdb])
        && prior
            .windows(6)
            .any(|w| w == [0x2c, 0x1a, 0x2c, 10, 0x2c, 0x21])
    {
        28 // punctuation after folding the ASCII alphanumeric ranges
    } else if prior.windows(4).any(|w| w == [0x3c, 0x22, 0x77, 0x18]) {
        0x22 / 2 + 1 // even record tags through 22h
    } else if reg == Reg::SI && prior.ends_with(&[0xb9, 0xff, 0xff, 0x8b, 0xd9]) {
        // Symbol type numbers start at 4fh. The displacement is biased;
        // the first handler follows the dense array.
        start += 2 * 0x4f;
        15
    } else if start < at && d.get(start + 4..start + 6) == Some(&[0x33, 0xdb]) && at - start <= 64 {
        2 // two passes, BX=0 and BX=2
    } else if (reg == Reg::DI && prior.windows(5).any(|w| w == [0xb9, 16, 0, 0x33, 0xff]))
        || prior.ends_with(&[0x32, 0xff, 0xd1, 0xe3])
    {
        16 // explicit loop count or low nibble type dispatch
    } else if start == end && prior.ends_with(&[0xac, 0x8a, 0xd8, 0x32, 0xff]) {
        // LODSB fetches an already scaled bytecode. Handler zero starts
        // immediately after the final word, including backward entries.
        word(d, start).unwrap_or(0).saturating_sub(disp) / 2
    } else if start == end && prior.ends_with(&[0xd1, 0xeb, 0xd1, 0xeb, 0xd1, 0xe3]) {
        // The CRT turns the offset of a float's exponent word into its type.
        word(d, start).unwrap_or(0).saturating_sub(disp) / 2
    } else if start > at && i.opcode == Opcode::Jmp {
        // Compiler directives have parallel flag and code arrays.
        before(code, at, 72)
            .find_map(|j| match j.ops.as_slice() {
                [Op::Reg(r), Op::Mem {
                    seg, base, disp: v, ..
                }] if *r == Reg::AX && *seg == Reg::CS && *base == Reg::BX => {
                    disp.checked_sub(*v as u16 as usize).map(|n| n / 2)
                }
                _ => None,
            })
            .unwrap_or_else(|| trailing(d, prior, start, disp))
    } else {
        0
    };
    if count > 128 {
        return Set::new();
    }
    targets(d, cs, start, 2, count)
}

// Pascal procedure variables: MOV [slot],offset; MOV [slot+2],CS.
// Keep the installer's CS and the stored IP until discovery follows the callback:
// a near branch in it can wrap differently under another segment alias.
pub(crate) fn far_callbacks(
    image: &Image,
    code: &Code,
    visited: &BTreeSet<(u16, u16)>,
) -> BTreeMap<usize, BTreeSet<(u16, u16)>> {
    let mut consumers = BTreeMap::<u16, Vec<usize>>::new();
    for i in code.values() {
        if let (
            Opcode::Lcall | Opcode::Ljmp,
            [Op::Mem {
                seg: Reg::DS,
                base: Reg::Absent,
                index: Reg::Absent,
                disp,
                width: 4,
            }],
        ) = (i.opcode, i.ops.as_slice())
        {
            if image
                .relocs
                .range(i.at..i.at + i.bytes.len())
                .next()
                .is_none()
            {
                consumers.entry(*disp as u16).or_default().push(i.at);
            }
        }
    }
    let mut result = BTreeMap::<_, BTreeSet<_>>::new();
    if consumers.is_empty() {
        return result;
    }
    for &(cs, ip) in visited {
        let at = crate::reloc::linear(cs, ip);
        let Some(first) = code.get(&at) else {
            continue; // undecodable
        };
        let Some((slot, Op::Imm(offset))) = direct_store(first) else {
            continue;
        };
        let Some(sites) = consumers.get(&slot) else {
            continue;
        };
        let next = at + first.bytes.len();
        let Some(second) = code.get(&next) else {
            continue;
        };
        let Some((high, source)) = direct_store(second) else {
            continue;
        };
        let end = next + second.bytes.len();
        let segment = match source {
            Op::Reg(Reg::CS) if image.relocs.range(at..end).next().is_none() => cs,
            Op::Imm(s) if image.relocs.range(at..end).copied().eq([end - 2]) => *s as u16,
            _ => continue,
        };
        if slot.checked_add(2) != Some(high)
            || usize::from(ip) + (end - at) > 65536
            || crate::reloc::linear(segment, *offset as u16) >= image.code.len()
        {
            continue;
        }
        for &site in sites {
            result
                .entry(site)
                .or_default()
                .insert((segment, *offset as u16));
        }
    }
    result
}

fn direct_store(i: &Insn) -> Option<(u16, &Op)> {
    match (i.opcode, i.ops.as_slice()) {
        (
            Opcode::Mov,
            [Op::Mem {
                seg: Reg::DS,
                base: Reg::Absent,
                index: Reg::Absent,
                disp,
                width: 2,
            }, src],
        ) => Some((*disp as u16, src)),
        _ => None,
    }
}

// AX may carry an immediate callback through a direct call or short jump
// to the procedure that stores it. The linker also shares one slot across
// several enumerators. Use decoded stores and incoming edges only.
fn callbacks(code: &Code, incoming: &Edges, slot: usize, cs: usize) -> Set {
    let mut out = Set::new();
    for i in code.values() {
        let [Op::Mem {
            seg,
            base,
            index,
            disp,
            ..
        }, src] = i.ops.as_slice()
        else {
            continue;
        };
        if i.opcode != Opcode::Mov
            || *seg != Reg::DS
            || *base != Reg::Absent
            || *index != Reg::Absent
            || *disp as u16 as usize != slot
        {
            continue;
        }
        match src {
            Op::Imm(v) if *v != 0 => {
                out.insert(cs + *v as u16 as usize);
            }
            Op::Reg(r) if *r == Reg::AX => {
                let arg = |at| before(code, at, 3).next().and_then(|j| load(j, Reg::AX));
                if let Some(v) = arg(i.at) {
                    out.insert(cs + v);
                }
                for (_, refs) in incoming.range(i.at.saturating_sub(12)..=i.at) {
                    out.extend(refs.iter().filter_map(|&at| arg(at)).map(|v| cs + v));
                }
            }
            _ => {}
        }
    }
    out
}

fn register(code: &Code, d: &[u8], incoming: &Edges, cs: usize, i: &Insn, r: Reg) -> Set {
    let mut out = Set::new();
    if i.opcode == Opcode::Jmp {
        if d[..i.at].ends_with(&[0xb0, 1, 0x9e]) && r == Reg::BX {
            // SAHF; JMP BX enters four-byte Jcc/JMP pairs; the last Jcc
            // falls through to MOV AL,0.
            for p in (i.at + 2..d.len()).step_by(4) {
                if !matches!(d[p], 0x70..=0x7f) {
                    break;
                }
                out.insert(p);
                if d.get(p + 2) != Some(&0xeb) {
                    break;
                }
            }
        } else if let Some(pop) =
            before(code, i.at, 48).find(|j| j.opcode == Opcode::Pop && j.ops == i.ops)
        {
            // Stack shims remove the return address and jump to it.
            for (_, refs) in incoming.range(pop.at.saturating_sub(28)..=pop.at).rev() {
                out.extend(
                    refs.iter()
                        .map(|a| &code[a])
                        .filter(|j| j.opcode == Opcode::Call)
                        .map(|j| j.at + j.bytes.len()),
                );
                if !out.is_empty() {
                    break;
                }
            }
        }
    } else if r == Reg::AX && d[..i.at].ends_with(&[0x03, 0xda, 0x03, 0xf2, 0xfc]) {
        // System's buffered reader passes the scanner in AX. A scanner
        // can return a different continuation in AX for the next buffer.
        for (_, refs) in incoming.range(i.at.saturating_sub(48)..i.at) {
            for &call in refs {
                if code[&call].opcode == Opcode::Call {
                    if let Some(off) = before(code, call, 16).find_map(|j| load(j, Reg::AX)) {
                        out.insert(cs + off);
                    }
                }
            }
        }
        let mut continuations = Set::new();
        for &entry in &out {
            for (_, j) in code.range(entry..entry + 48) {
                if code
                    .get(&(j.at + j.bytes.len()))
                    .is_some_and(|next| next.opcode == Opcode::Ret)
                {
                    continuations.extend(load(j, Reg::AX).map(|v| cs + v));
                }
                if j.opcode == Opcode::Retf {
                    break;
                }
            }
        }
        out.extend(continuations);
    } else if r == Reg::SI {
        // The 5.5 heap walker calls SI. Its caller exchanges the builtin
        // payload in AX with SI, then fetches CS:[SI+2]. Follow only records
        // for that handler, not other payloads such as instruction bytes.
        for (_, refs) in incoming.range(i.at.saturating_sub(96)..=i.at) {
            for &call in refs {
                if !d[..call].ends_with(&[0x2e, 0x8b, 0x74, 2]) {
                    continue;
                }
                let Some(entry) = before(code, call, 64).find(|j| j.bytes == [0x96]) else {
                    continue;
                };
                for rows in code.values().filter_map(|j| builtins(d, cs, j)) {
                    for (t, payload) in rows {
                        if t == entry.at {
                            out.extend(word(d, cs + payload + 2).map(|v| cs + v));
                        }
                    }
                }
            }
        }
    } else if r == Reg::BP {
        // The linker's record walkers inherit BP from their caller.
        out.extend(
            code.range(cs..i.at)
                .filter_map(|(_, j)| load(j, r))
                .map(|v| cs + v),
        );
    } else {
        // Selection ladders load alternate offsets before converging on CALL.
        for j in before(code, i.at, 48) {
            if j.opcode == Opcode::Call {
                break;
            }
            if let Some(v) = load(j, r) {
                out.insert(cs + v);
            }
        }
    }
    out
}

// Turbo Pascal TextRec: AssignCrt installs OpenFunc as CS:offset.
// Open selects input/output callbacks, then stores InOutFunc, FlushFunc
// and CloseFunc. System.Assign uses relocated segment immediates instead.
// Slot zero denotes the indexed call shared by Open, InOut and Close.
fn text_drivers(image: &Image, code: &Code, bases: &Set, slot: u8) -> Set {
    let d = &image.code;
    let mut out = Set::new();
    for &at in code.keys() {
        let Some(&cs) = bases.range(..=at).next_back() else {
            continue;
        };
        let bytes = &d[at..];
        match bytes {
            [0xc7, 0x45, 16, _, _, 0x8c, 0x4d, 18, ..] if slot == 0 => {
                out.insert(cs + word(d, at + 3).unwrap());
            }
            [0xb8, _, _, 0xab, 0xb8, _, _, 0xab, 0x33, 0xc0, 0xb9, 14, 0, 0xf3, 0xab, ..]
                if slot == 0 && image.relocs.contains(&(at + 5)) =>
            {
                out.insert(word(d, at + 5).unwrap() * 16 + word(d, at + 1).unwrap());
            }
            [0xb8, _, _, 0xbb, _, _, 0x8b, 0xcb, 0x81, 0x7d, 2, 0xb1, 0xd7, ..]
                if matches!(
                    bytes.get(20..31),
                    Some([0xb8, _, _, 0x8b, 0xd8, 0x89, 0x45, 20, 0x8c, 0x4d, 22])
                ) =>
            {
                let input = cs + word(d, at + 1).unwrap();
                let close = cs + word(d, at + 4).unwrap();
                let output = cs + word(d, at + 21).unwrap();
                if slot != 24 {
                    out.insert(input);
                }
                if slot != 20 {
                    out.insert(close);
                }
                out.insert(output);
            }
            [0xb8, _, _, 0xba, _, _, ..]
                if image.relocs.contains(&(at + 4))
                    && bytes[..bytes.len().min(80)]
                        .windows(6)
                        .any(|s| s == [0x89, 0x45, 20, 0x89, 0x55, 22]) =>
            {
                if slot != 24 || bytes[6..].starts_with(&[0x8b, 0xc8]) {
                    out.insert(word(d, at + 4).unwrap() * 16 + word(d, at + 1).unwrap());
                }
            }
            [0xc7, 0x45, 28, _, _, 0xc7, 0x45, 30, _, _, ..]
                if slot == 0 && image.relocs.contains(&(at + 8)) =>
            {
                out.insert(word(d, at + 8).unwrap() * 16 + word(d, at + 3).unwrap());
            }
            _ => {}
        }
    }
    out
}

// Borland's large-model CRT passes DGROUP in DX and saves it in CS.
// The startup/cleanup walkers consume six-byte (kind, priority, IP, CS) records.
pub(crate) fn borland_dgroup(image: &Image) -> Option<usize> {
    let d = &image.code;
    if d.first() != Some(&0xba)
        || d.get(3..6) != Some(&[0x2e, 0x89, 0x16])
        || d.get(8..12) != Some(&[0xb4, 0x30, 0xcd, 0x21])
        || !image.relocs.contains(&1)
    {
        return None;
    }
    Some(word(d, 1)? * 16)
}

fn borland(image: &Image, code: &Code, tables: &Edges) -> (Edges, Set) {
    let d = &image.code;
    let mut edges = Edges::new();
    let mut overlays = Set::new();
    let Some(ds) = borland_dgroup(image) else {
        return (edges, overlays);
    };
    let mut hooks = BTreeMap::<usize, Set>::new();
    let mut args = BTreeMap::<usize, Set>::new();
    for &p in &image.relocs {
        if p >= ds + 2 && word(d, p) == Some(0) {
            if let Some(ip) = word(d, p - 2) {
                hooks.entry(p - ds - 2).or_default().insert(ip);
            }
        }
        if let Some([0xc7, 6, a, b, 0, 0, 0xc7, 6, c, e, l, h]) = d.get(p.saturating_sub(4)..p + 8)
        {
            let slot = u16::from_le_bytes([*c, *e]);
            if slot.checked_add(2) == Some(u16::from_le_bytes([*a, *b]))
                && code.contains_key(&(p - 4))
            {
                hooks
                    .entry(slot as usize)
                    .or_default()
                    .insert(u16::from_le_bytes([*l, *h]) as usize);
            }
        }
    }
    for i in code
        .values()
        .filter(|i| i.opcode == Opcode::Call && i.targets.len() == 1)
    {
        let mut entry = i.targets[0];
        let prior = &d[..i.at];
        if let [.., 0xbe, a, b, 0xbf, c, e] = prior {
            let start = ds + u16::from_le_bytes([*a, *b]) as usize;
            let end = ds + u16::from_le_bytes([*c, *e]) as usize;
            if let Some(table) = d.get(start..end) {
                for (n, row) in table.chunks_exact(6).enumerate() {
                    if row[0] > 1
                        || row[4..] != [0, 0]
                        || image.relocs.contains(&(start + 6 * n + 4)) != (row[0] == 1)
                    {
                        continue;
                    }
                    let op = if row[0] == 1 { 0x5f } else { 0x57 };
                    for (&site, j) in code.range(entry..entry + 100) {
                        if j.bytes == [0x26, 0xff, op, 2] {
                            edges.entry(site).or_default().insert(word(row, 2).unwrap());
                            // The argv initializer saves its near return IP
                            // in DGROUP while it replaces the startup stack.
                            let ip = word(row, 2).unwrap();
                            if let Some([0x8f, 6, l, h, 0x8f, 6, _, _, 0x8f, 6, _, _]) =
                                d.get(ip..ip + 12)
                            {
                                for (&ret, k) in code.range(ip..ip + 512) {
                                    if k.bytes == [0xff, 0x26, *l, *h] {
                                        edges.entry(ret).or_default().insert(site + j.bytes.len());
                                    }
                                }
                            }
                        }
                    }
                }
            }
        }
        // Floating-point scanners are reached through a vector in DGROUP.
        if let Some([0xff, 0x26, l, h]) = d.get(entry..entry + 4) {
            let slot = ds + usize::from(u16::from_le_bytes([*l, *h]));
            entry = word(d, slot).unwrap_or(entry);
        }
        if d.get(entry..entry + 3) == Some(&[0x55, 0x8b, 0xec]) {
            for j in before(code, i.at, 24) {
                if j.control {
                    break;
                }
                if let Some(ip) = load(j, Reg::AX) {
                    if d.get(j.at + 3) == Some(&0x50)
                        && d.get(ip..ip + 3) == Some(&[0x55, 0x8b, 0xec])
                    {
                        args.entry(entry).or_default().insert(ip);
                    }
                }
            }
        }
    }
    // Follow the formatter and its helpers that forward the get/unget pair.
    for (entry, callbacks) in args {
        let mut pending = vec![entry];
        let mut seen = Set::new();
        while let Some(at) = pending.pop() {
            if !seen.insert(at) {
                continue;
            }
            let Some(i) = code.get(&at) else { continue };
            if i.fallthrough {
                pending.push(at + i.bytes.len());
            }
            if !i.opcode.is_call()
                || i.targets
                    .iter()
                    .any(|&t| t >= entry && t < at && !d[t..].starts_with(&[0x55, 0x8b, 0xec]))
                || i.targets.contains(&(at + 3))
                || d[..at].ends_with(&[0xff, 0x76, 6, 0xff, 0x76, 4])
            {
                pending.extend(&i.targets);
                pending.extend(tables.get(&at).into_iter().flatten());
                if i.targets.contains(&(at + 3)) && d.get(at + 3) == Some(&0xe9) {
                    pending.push(at + 6);
                }
            }
            if matches!(i.bytes.as_slice(), [0xff, 0x56, 4 | 6 | 14]) {
                edges.entry(at).or_default().extend(&callbacks);
            }
        }
    }
    for (&at, i) in code {
        match i.bytes.as_slice() {
            [0xff, 0xe3] if matches!(&d[..at], [.., 0xd1, 0xe3, 0xf7, 0xdb, 0x81, 0xc3, _, _]) => {
                // Jump into a suffix of an unrolled ADD AX,CX sequence.
                let mut p = at + 2;
                if d.get(p) == Some(&0x90) {
                    p += 1;
                }
                let first = p;
                while d.get(p..p + 2) == Some(&[3, 0xc1]) {
                    p += 2;
                }
                if p > first
                    && p % 16 == (word(d, at - 2).unwrap() + 14) % 16
                    && d[p..].starts_with(&[2, 0x66, 8])
                {
                    edges.entry(at).or_default().extend((first..=p).step_by(2));
                }
            }
            [0xff, 0x1e, _, _] => {
                if let Some(set) = hooks.get(&word(d, at + 2).unwrap()) {
                    edges.insert(at, set.clone());
                }
            }
            // The version 2 exit path calls hooks named by near pointers.
            [0xff, 0x16, l, h] if at < 0x200 => {
                let slot = ds + usize::from(u16::from_le_bytes([*l, *h]));
                let set = edges.entry(at).or_default();
                set.extend(word(d, slot).filter(|&ip| ip > 0 && ip < ds));
                set.extend(code.values().filter_map(|j| match j.bytes.as_slice() {
                    [0xc7, 6, a, b, v, w] if (a, b) == (l, h) => {
                        Some(usize::from(u16::from_le_bytes([*v, *w])))
                    }
                    _ => None,
                }));
            }
            // Version 2 loads the saved DGROUP into ES for the vector.
            [0x26, 0xff, 0x26, l, h] if d[..at].ends_with(&[0x2e, 0x8e, 6, d[6], d[7]]) => {
                let slot = ds + usize::from(u16::from_le_bytes([*l, *h]));
                let ip = word(d, slot).filter(|&ip| ip > 0 && ip < ds);
                edges.entry(at).or_default().extend(ip);
            }
            [0xff, 0x26, _, _] if at < ds => {
                let slot = ds + word(d, at + 2).unwrap();
                if let Some(ip) = word(d, slot).filter(|_| !unlinked(image, ds, slot)) {
                    if ip > 0 && ip < ds {
                        edges.entry(at).or_default().insert(ip);
                    }
                }
            }
            [0xff, 0xe1] if d[..at].ends_with(&[0x59, 0x83, 0xc1, 3]) => {
                // scanf: CALL $+3; JMP helper; helper skips the JMP on return.
                for (&p, j) in code.range(..at) {
                    if j.bytes.len() == 3
                        && j.opcode == Opcode::Jmp
                        && d[..p].ends_with(&[0xe8, 0, 0])
                        && j.targets.iter().any(|&t| t < at && at - t < 128)
                    {
                        edges.entry(at).or_default().insert(p + 3);
                    }
                }
            }
            _ => {}
        }
    }
    // Use the callback discovered through the caller's control flow. The
    // distance between the wrapper entry and CALL [BP+4] varies by CRT.
    edges.retain(|&at, set| {
        if code[&at].bytes == [0xff, 0x56, 4]
            && d[..at].ends_with(&[
                0xff, 0x76, 0xfa, 0xff, 0x76, 0xf8, 0xff, 0x76, 0xfe, 0xff, 0x76, 0xfc, 0xff, 0x76,
                8, 0xff, 0x76, 6,
            ])
            && overlay(d, set)
        {
            overlays.insert(at);
            return false;
        }
        true
    });
    (edges, overlays)
}

/// Calls to the exec loader. They have no destinations: a seam replaces them.
pub(crate) fn overlays(image: &Image, code: &Code, indirect: &Edges) -> Set {
    borland(image, code, indirect).1
}

// Borland's exec loader copies itself to the environment block and replaces
// the whole DOS process. Intercept the caller before it destroys the image.
fn overlay(d: &[u8], set: &Set) -> bool {
    let Some(&entry) = set.first() else {
        return false;
    };
    let Some(body) = d.get(entry..entry + 40) else {
        return false;
    };
    set.len() == 1
        && body.starts_with(&[
            0x55, 0x8b, 0xec, 0x83, 0xec, 12, 0xfc, 0x56, 0x1e, 0x57, 6, 0xa1, 0x77, 0, 0x2e, 0xa3,
        ])
        && body[18..]
            == [
                0xb8, 0, 0x3d, 0x1e, 0xc5, 0x56, 4, 0xcd, 0x21, 0x1f, 0x89, 0x46, 0xfe, 0x73, 3,
                0xe9, 0xff, 1, 0x8e, 6, 0x7b, 0,
            ]
}

// Without floating-point formatting, the symbol of its vector falls on the
// startup table that follows. Such a stub has no destination.
fn unlinked(image: &Image, ds: usize, slot: usize) -> bool {
    borland_walker(image).is_some()
        && image.code[..0x200].windows(7).any(|s| {
            matches!(s, [0xbe, a, b, 0xbf, c, e, 0xe8]
                if (ds + usize::from(u16::from_le_bytes([*a, *b]))
                    ..ds + usize::from(u16::from_le_bytes([*c, *e])))
                    .contains(&slot))
        })
}

/// The version 2 startup turns its table walker from ascending to descending
/// priority for the exit table by patching two instructions. Return the
/// walker and the two patching instructions.
pub(crate) fn borland_walker(image: &Image) -> Option<(usize, [usize; 2])> {
    let d = &image.code;
    borland_dgroup(image)?;
    let at = d.get(..0x200)?.windows(12).position(|s| {
        s.starts_with(&[0x2e, 0xc6, 6]) && s[5..9] == [0x72, 0x2e, 0xc6, 6] && s[11] == 0
    })?;
    let walker = word(d, at + 9)? - 1;
    let body = [
        0xb4, 0xff, 0x8b, 0xd7, 0x8b, 0xde, 0x3b, 0xdf, 0x74, 0x14, 0x80, 0x3f, 0xff, 0x74, 0x0a,
        0x38, 0x67, 1, 0x77, 5, 0x8a, 0x67, 1, 0x8b, 0xd3, 0x83, 0xc3, 6, 0xeb, 0xe8,
    ];
    (word(d, at + 3)? == walker + 18 && d.get(walker..)?.starts_with(&body))
        .then_some((walker, [at, at + 6]))
}

// An unreferenced atexit registrar leaves the CRT exit loop empty. Require
// the initialized count, loop guard and matching decrement/index sequence.
pub(crate) fn empty_crt_call(image: &Image, code: &Code, at: usize) -> bool {
    let d = &image.code;
    let Some(ds) = borland_dgroup(image) else {
        return false;
    };
    if let Some([0xff, 0x26, l, h]) = d.get(at..at + 4) {
        return unlinked(image, ds, ds + usize::from(u16::from_le_bytes([*l, *h])));
    }
    let walker = borland_walker(image).map(|w| w.0);
    if matches!(d.get(at..at + 4), Some([0x26, 0xff, 0x5f, 2]))
        && (d[..at].ends_with(&[0x26, 0x80, 0x3f, 0, 0x26, 0xc6, 7, 0xff, 6, 0x74, 7])
            || walker == Some(at.wrapping_sub(52)))
    {
        let mut found = false;
        for i in code.values().filter(|i| {
            i.opcode == Opcode::Call
                && i.targets.iter().any(|&p| match walker {
                    Some(walker) => p == walker,
                    None => p < at && at - p < 100,
                })
        }) {
            let [.., 0xbe, a, b, 0xbf, c, e] = &d[..i.at] else {
                return false;
            };
            let Some(rows) = d.get(
                ds + u16::from_le_bytes([*a, *b]) as usize
                    ..ds + u16::from_le_bytes([*c, *e]) as usize,
            ) else {
                return false;
            };
            if rows.len() % 6 != 0 || rows.chunks_exact(6).any(|r| r[0] != 0) {
                return false;
            }
            found |= !rows.is_empty();
        }
        return found;
    }
    let (a, b, decrement) = match &d[..at] {
        [.., 0xff, 0x0e, a, b, 0x8b, 0x1e, c, e, 0xd1, 0xe3, 0xd1, 0xe3]
            if (a, b) == (c, e)
                && d[at..].starts_with(&[0xff, 0x9f])
                && d[at + 4..].starts_with(&[0x83, 0x3e, *a, *b, 0, 0x75, 0xe9]) =>
        {
            (a, b, at - 12)
        }
        // Near pointers, with the count tested as it is decremented.
        [.., 0xeb, 0x0a, 0x8b, 0x1e, a, b, 0xd1, 0xe3]
            if d[at..].starts_with(&[0xff, 0x97])
                && d[at + 4..]
                    .starts_with(&[0xa1, *a, *b, 0xff, 0x0e, *a, *b, 0x0b, 0xc0, 0x75, 0xeb]) =>
        {
            (a, b, at + 7)
        }
        _ => return false,
    };
    let count = u16::from_le_bytes([*a, *b]);
    word(d, ds + count as usize) == Some(0)
        && !code.values().any(|i| {
            i.at != decrement
                && i.at != at + 4
                && matches!(i.ops.first(), Some(Op::Mem {
                    seg: Reg::DS, base: Reg::Absent, disp, ..
                }) if *disp as u16 == count)
        })
}

// Relocated far transfers miss modules entered only through a pointer. If
// the site never ran in the nearest known segment, use one where it did.
fn segment(visited: &BTreeSet<(u16, u16)>, nearest: usize, at: usize) -> usize {
    let runs = |base: usize| {
        u16::try_from(base / 16)
            .ok()
            .zip(u16::try_from(at - base).ok())
            .is_some_and(|addr| visited.contains(&addr))
    };
    if runs(nearest) {
        return nearest;
    }
    (at.saturating_sub(65535).div_ceil(16)..=at / 16)
        .rev()
        .map(|seg| seg * 16)
        .find(|&base| runs(base))
        .unwrap_or(nearest)
}

/// `visited` holds the CS:IP addresses that discovery has reached.
pub fn resolve(
    image: &Image,
    code: &Code,
    visited: &BTreeSet<(u16, u16)>,
) -> BTreeMap<usize, BTreeSet<usize>> {
    let d = &image.code;
    let mut bases = Set::from([image.cs as usize * 16]);
    for &p in &image.relocs {
        if p >= 3 && matches!(d.get(p - 3), Some(0x9a | 0xea)) {
            if let Some(s) = word(d, p) {
                bases.insert(s * 16);
            }
        }
    }
    let mut incoming = Edges::new();
    for j in code.values() {
        for &t in &j.targets {
            incoming.entry(t).or_default().insert(j.at);
        }
    }
    let mut result = Edges::new();
    for i in code.values() {
        let at = i.at;
        let Some(&nearest) = bases.range(..=at).next_back() else {
            continue;
        };
        let cs = segment(visited, nearest, at);
        let mut site = at;
        let mut out = match (i.opcode, i.ops.as_slice()) {
            (Opcode::Call, _)
                if i.bytes == [0xff, 0x14]
                    && matches!(
                        &d[..at],
                        [
                            ..,
                            0x83,
                            0xfb,
                            _,
                            0x76,
                            2,
                            0x33,
                            0xdb,
                            0xd1,
                            0xe3,
                            0xbe,
                            _,
                            _,
                            3,
                            0xf3
                        ]
                    ) =>
            {
                let mut set = Set::new();
                for (&p, j) in code.range(cs..at) {
                    if j.bytes[0] == 0xbf
                        && j.bytes[1..] == d[at - 4..at - 2]
                        && d[p + 3..].starts_with(&[0x8c, 0xd8, 0x8e, 0xc0])
                    {
                        for item in d[p + 7..].chunks_exact(4).take(usize::from(d[at - 12]) + 1) {
                            let [0xb8, l, h, 0xab] = item else { break };
                            set.insert(cs + usize::from(u16::from_le_bytes([*l, *h])));
                        }
                    }
                }
                set
            }
            (Opcode::Call, _)
                if i.bytes == [0xff, 0x14]
                    && d[..at]
                        .ends_with(&[0xd1, 0xe0, 3, 0xf0, 0x8b, 4, 0x3d, 0, 0, 0x58, 0x74, 7])
                    && at >= 15
                    && d[at - 15] == 0xbe =>
            {
                let mut set = Set::new();
                for (&p, j) in code.range(cs..at) {
                    if j.bytes[0] == 0xbf
                        && j.bytes[1..] == d[at - 14..at - 12]
                        && d[p + 3..].starts_with(&[0x8c, 0xd8, 0x8e, 0xc0])
                    {
                        let Some([.., 0xb0, vector, 0xe8, _, _]) = d.get(..p) else {
                            continue;
                        };
                        let mut selectors = Set::new();
                        for k in code.values() {
                            if k.bytes == [0xcd, *vector] {
                                if let Some(ah) = before(code, k.at, 16)
                                    .take_while(|j| !j.control)
                                    .find_map(|j| load(j, Reg::AH))
                                {
                                    selectors.insert(ah);
                                } else {
                                    selectors.extend(0..256);
                                }
                            }
                            // int86x wrapper: the first byte argument becomes AH.
                            if k.opcode == Opcode::Lcall
                                && d[..k.at].ends_with(&[0xb8, *vector, 0, 0x50])
                                && k.at >= 55
                            {
                                for caller in
                                    code.values().filter(|j| j.targets.contains(&(k.at - 55)))
                                {
                                    if let [.., 0xb0, n, 0x50, 0x0e] = &d[..caller.at] {
                                        selectors.insert(*n as usize);
                                    } else {
                                        selectors.extend(0..256);
                                    }
                                }
                            }
                        }
                        for (n, item) in d[p + 7..].chunks_exact(4).take(256).enumerate() {
                            let [0xb8, l, h, 0xab] = item else { break };
                            let off = u16::from_le_bytes([*l, *h]);
                            if off != 0 && selectors.contains(&n) {
                                set.insert(cs + off as usize);
                            }
                        }
                    }
                }
                set
            }
            (Opcode::Lcall, _)
                if i.bytes == [0x26, 0xff, 0x19] && d[..at].ends_with(&[6, 0x57, 6, 0x57]) =>
            {
                text_drivers(image, code, &bases, 0)
            }
            (Opcode::Lcall, _)
                if matches!(i.bytes.as_slice(), [0x26, 0xff, 0x5f, 20 | 24])
                    && d[..at].ends_with(&[6, 0x53]) =>
            {
                text_drivers(image, code, &bases, i.bytes[3])
            }
            (
                Opcode::Call | Opcode::Jmp,
                [Op::Mem {
                    seg, base, disp, ..
                }],
            ) if *seg == Reg::CS => {
                indexed(code, &incoming, d, cs, i, *base, *disp as u16 as usize)
            }
            (
                Opcode::Call | Opcode::Jmp,
                [Op::Mem {
                    seg, base, disp, ..
                }],
            ) if *seg == Reg::DS && *base == Reg::Absent => {
                callbacks(code, &incoming, *disp as u16 as usize, cs)
            }
            (Opcode::Call | Opcode::Jmp, [Op::Reg(r)]) => register(code, d, &incoming, cs, i, *r),
            (
                Opcode::Lcall | Opcode::Ljmp,
                [Op::Mem {
                    seg,
                    base,
                    index,
                    disp,
                    ..
                }],
            ) if *seg == Reg::CS && *base == Reg::Absent && *index == Reg::Absent => {
                let p = cs + *disp as u16 as usize;
                if !image.relocs.contains(&(p + 2)) {
                    continue;
                }
                word(d, p)
                    .zip(word(d, p + 2))
                    .map(|(off, s)| Set::from([s * 16 + off]))
                    .unwrap_or_default()
            }
            (Opcode::Ret, _) if at >= 17 && d[at - 17..at].starts_with(&[0x2e, 0xff, 0xb7]) => {
                let Some(v) = word(d, at - 14) else { continue };
                if cs + v != at + 1 {
                    continue;
                }
                let n = word(d, at + 1).unwrap_or(0).saturating_sub(v) / 2;
                if n > 128 {
                    continue;
                }
                targets(d, cs, at + 1, 2, n)
            }
            (Opcode::Retf, _)
                if at >= 37
                    && d[at - 23..at].starts_with(&[0x0e, 0x51])
                    && d[at - 37..at].starts_with(&[0x8b, 0x0e]) =>
            {
                callbacks(code, &incoming, word(d, at - 35).unwrap(), cs)
            }
            (Opcode::Call, [Op::Imm(_)])
                if target_starts_with(d, i, &[0x8b, 0xcb, 0x2e, 0x8a, 7, 0x83, 0xc3, 3]) =>
            {
                let Some(v) = before(code, at, 3).next().and_then(|j| load(j, Reg::BX)) else {
                    continue;
                };
                // The lookup result can also be pushed as a synthetic return.
                let Some(j) = code
                    .range(at + 3..at + 40)
                    .map(|(_, j)| j)
                    .find(|j| matches!(j.bytes.as_slice(), [0xff, 0xd3] | [0x53]))
                else {
                    continue;
                };
                site = j.at;
                keyed(d, cs, cs + v, true)
            }
            _ => continue,
        };
        out.retain(|&t| t < d.len());
        if !out.is_empty() {
            result.entry(site).or_default().extend(out);
        }
    }
    for (site, targets) in borland(image, code, &result).0 {
        result.entry(site).or_default().extend(targets);
    }
    result
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    #[ignore = "uses the TPC executables"]
    fn installed_dispatch_graphs() {
        for dir in ["tp55", "tp70", "tp701"] {
            let key = format!("{}_DIR", dir.to_uppercase());
            let path = std::env::var_os(key)
                .map(std::path::PathBuf::from)
                .unwrap_or_else(|| {
                    std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
                        .join("corpus")
                        .join("core")
                        .join(dir)
                        .join("bin")
                });
            let exe = std::fs::read(path.join("TPC.EXE")).unwrap();
            let img = crate::mz::parse(&exe).unwrap().image;
            let mut plan = crate::discover::discover(&img).unwrap();
            crate::seam::analyze(&img, &mut plan).unwrap();
            crate::verify::verify(&img, &plan).unwrap();
            let consumers = |opcode: &[u8]| {
                plan.indirect
                    .iter()
                    .filter_map(|(at, candidates)| {
                        (plan.code[at].bytes == opcode).then_some(candidates.len())
                    })
                    .collect::<Vec<_>>()
            };
            // Near SI heap callbacks and BP linker callbacks have two
            // distinct providers each. Check the sets beyond nonemptiness.
            if dir == "tp55" {
                assert_eq!(consumers(&[0xff, 0xd6]), [2]);
            } else {
                assert_eq!(consumers(&[0xff, 0xd5]), [2, 2, 2]);
            }
        }
    }

    fn image(bytes: &[u8]) -> Image {
        Image {
            code: bytes.to_vec(),
            cs: 0,
            ip: 0,
            relocs: Set::new(),
        }
    }

    #[test]
    fn out_of_range_call_is_not_a_table_lookup() {
        let img = image(&[0xe8, 2, 0, 0xc3]); // call 5; ret
        assert_eq!(
            crate::discover::discover(&img).unwrap_err(),
            "target 0000:0005 outside load module"
        );
    }

    #[test]
    fn out_of_range_branch_is_not_a_record_search() {
        // mov bx,0; je 11; call cs:[bx+1]; ret
        let img = image(&[0xbb, 0, 0, 0x74, 6, 0x2e, 0xff, 0x57, 1, 0xc3]);
        assert_eq!(
            crate::discover::discover(&img).unwrap_err(),
            "target 0000:000b outside load module"
        );
    }

    #[test]
    fn far_callback_uses_installers_cs_for_wrapping_branch() {
        let mut img = image(&[
            0x9a, 8, 0, 1, 0, // call 1:8 to install 1:0
            0xff, 0x1e, 0xb0, 0, 0xc3, // call far [b0]; ret
        ]);
        img.relocs.insert(3);
        img.code.resize(65552, 0xcb);
        img.code[16..18].copy_from_slice(&[0xeb, 0xfb]);
        img.code[24..34].copy_from_slice(&[
            0xc7, 6, 0xb0, 0, 0, 0, // mov [b0],0
            0x8c, 0x0e, 0xb2, 0, // mov [b2],cs
        ]);
        let plan = crate::discover::discover(&img).unwrap();
        assert_eq!(plan.indirect[&5], Set::from([16]));
        assert_eq!(plan.code[&16].targets, [65549]);
        assert!(plan.roots.contains(&9));
        crate::verify::verify(&img, &plan).unwrap();
    }

    #[test]
    fn far_callbacks_keep_pairs_and_consumers_separate() {
        let mut img = image(&[
            0xc7, 6, 0x40, 0, 48, 0, 0x8c, 0x0e, 0x42, 0, // [40] = CS:48
            0xc7, 6, 0x40, 0, 49, 0, 0x8c, 0x0e, 0x42, 0, // [40] = CS:49
            0xc7, 6, 0x50, 0, 50, 0, 0x8c, 0x0e, 0x52, 0, // [50] = CS:50
            0xff, 0x1e, 0x40, 0, 0xff, 0x2e, 0x50, 0, // call far [40]; jmp far [50]
            0xc7, 6, 0x40, 0, 51, 0, 0x8c, 0x0e, 0x42, 0, // unreachable
            0xcb, 0xcb, 0xcb, 0xcb,
        ]);
        let plan = crate::discover::discover(&img).unwrap();
        assert_eq!(plan.indirect[&30], Set::from([48, 49]));
        assert_eq!(plan.indirect[&34], Set::from([50]));
        assert!(!plan.code.contains_key(&51));

        img.code[8] = 0x44; // mismatched high word
        img.code[17] = 0x1e; // DS instead of CS
        img.relocs.insert(24); // relocated offset is not an IP
        let plan = crate::discover::discover(&img).unwrap();
        assert!(plan.indirect.is_empty());
        assert!(crate::verify::verify(&img, &plan)
            .unwrap_err()
            .contains("unresolved indirect (2)"));
    }

    #[test]
    fn text_record_open_installs_crt_callbacks_in_another_segment() {
        let mut d = vec![0xcb; 128];
        // Call AssignCrt at 2:0 and then the indexed TextRec dispatcher.
        d[..13].copy_from_slice(&[0x9a, 0, 0, 2, 0, 6, 0x57, 6, 0x57, 0x26, 0xff, 0x19, 0xcb]);
        d[32..40].copy_from_slice(&[0xc7, 0x45, 16, 16, 0, 0x8c, 0x4d, 18]);
        let mut img = image(&d);
        img.relocs.insert(3);
        let p = crate::discover::discover(&img).unwrap();
        assert_eq!(p.indirect[&9], Set::from([48]));
        assert!(p.roots.contains(&48));
        img.code[39] = 20;
        assert!(crate::discover::discover(&img).unwrap().indirect.is_empty());
    }

    #[test]
    fn borland_switch_uses_inclusive_unsigned_bound() {
        let img = image(&[
            0x83, 0xfb, 1, 0x76, 3, 0xe9, 7, 0, 0xd1, 0xe3, 0x2e, 0xff, 0xa7, 18, 0, 0xc3, 0xc3,
            0xc3, 16, 0, 17, 0, 15, 0,
        ]);
        let plan = crate::discover::discover(&img).unwrap();
        assert_eq!(plan.indirect[&10], Set::from([16, 17]));
    }

    #[test]
    fn borland_cpp_switches_scale_with_add() {
        for (code, site) in [
            // cmp bx,1; ja default; add bx,bx; jmp cs:[bx+15]
            (
                &[
                    0x83, 0xfb, 1, 0x77, 7, 3, 0xdb, 0x2e, 0xff, 0xa7, 15, 0, 0xc3, 0xc3, 0xc3, 12,
                    0, 13, 0,
                ][..],
                7,
            ),
            // jbe scale; jmp default
            (
                &[
                    0x83, 0xfb, 1, 0x76, 3, 0xe9, 7, 0, 3, 0xdb, 0x2e, 0xff, 0xa7, 18, 0, 0xc3,
                    0xc3, 0xc3, 15, 0, 16, 0,
                ],
                10,
            ),
        ] {
            let plan = crate::discover::discover(&image(code)).unwrap();
            let first = site + 5;
            assert_eq!(plan.indirect[&site], Set::from([first, first + 1]));
        }
    }

    #[test]
    fn keyed_search_with_near_default_jump() {
        let img = image(&[
            0xb9, 2, 0, 0xbb, 31, 0, // mov cx,2; mov bx,keys
            0x2e, 0x8b, 7, 0x3b, 0x46, 0xfa, 0x74, 8, // cmp cs:[bx],[bp-6]; je found
            0x83, 0xc3, 2, 0xe2, 0xf3, 0xe9, 6, 0, // next key; jmp default
            0x2e, 0xff, 0x67, 4, 0xc3, 0xc3, 0xc3, 0xc3, 0xc3, // jmp cs:[bx+4]
            5, 0, 200, 0, 26, 0, 27, 0,
        ]);
        let plan = crate::discover::discover(&img).unwrap();
        assert_eq!(plan.indirect[&22], Set::from([26, 27]));
    }

    #[test]
    fn mode_table_after_routine_skips_unsupported_modes() {
        let mut code = vec![
            0x8b, 0x1e, 0x80, 0x96, 0x2e, 0xff, 0xa7, 11, 0, // jmp cs:[bx+11]
            0xc3, 0xc3, 9, 0, 0, 0, 10, 0, 9, 0, // handlers; table
            0x55, 0x8b, 0xec, 0xc3, // next routine
        ];
        let plan = crate::discover::discover(&image(&code)).unwrap();
        assert_eq!(plan.indirect[&4], Set::from([9, 10]));
        code[..4].fill(0x90); // the index is not a mode variable
        assert!(crate::discover::discover(&image(&code))
            .unwrap()
            .indirect
            .is_empty());
    }

    #[test]
    fn float_type_table_ends_at_first_handler() {
        let img = image(&[
            0xd1, 0xeb, 0xd1, 0xeb, 0xd1, 0xe3, 0x2e, 0xff, 0xa7, 11, 0, 15, 0, 16, 0, 0xc3, 0xc3,
        ]);
        let plan = crate::discover::discover(&img).unwrap();
        assert_eq!(plan.indirect[&6], Set::from([15, 16]));
    }

    #[test]
    fn float_scanner_callbacks_pass_through_a_vector() {
        let mut img = image(&[
            0xba, 0x10, 0, 0x2e, 0x89, 0x16, 0xf0, 0, 0xb4, 0x30, 0xcd, 0x21, // startup
            0xb8, 64, 0, 0x50, 0xb8, 72, 0, 0x50, 0xe8, 1, 0, 0xc3, // scan(unget, get)
            0xff, 0x26, 8, 0, // jmp [8]
        ]);
        img.relocs.insert(1);
        img.code.resize(0x120, 0xc3);
        for at in [64, 72] {
            img.code[at..at + 5].copy_from_slice(&[0x55, 0x8b, 0xec, 0x5d, 0xc3]);
        }
        img.code[48..56].copy_from_slice(&[0x55, 0x8b, 0xec, 0xff, 0x56, 4, 0x5d, 0xc3]);
        img.code[0x108] = 48;
        img.code[0x109] = 0;
        let plan = crate::discover::discover(&img).unwrap();
        assert_eq!(plan.indirect[&24], Set::from([48]));
        assert_eq!(plan.indirect[&51], Set::from([64, 72]));
    }

    #[test]
    fn scanner_returns_a_refill_continuation() {
        let mut d = vec![0xc3; 64];
        d[..6].copy_from_slice(&[0xb8, 32, 0, 0xe8, 4, 0]);
        d[10..17].copy_from_slice(&[3, 0xda, 3, 0xf2, 0xfc, 0xff, 0xd0]);
        d[32..35].copy_from_slice(&[0xb8, 48, 0]);
        let p = crate::discover::discover(&image(&d)).unwrap();
        assert_eq!(p.indirect[&15], Set::from([32, 48]));
    }

    #[test]
    fn shared_dispatch_uses_both_incoming_table_bases() {
        let mut d = vec![0xc3; 96];
        // JZ 7; MOV BX,48; JMP 10; MOV BX,64; then a common indexer.
        d[..10].copy_from_slice(&[0x74, 5, 0xbb, 48, 0, 0xeb, 3, 0xbb, 64, 0]);
        d[10..30].copy_from_slice(&[
            0xa0, 0, 1, 0x32, 0xe4, 0xd1, 0xe0, 0xd1, 0xe0, 0x03, 0xd8, 0x2e, 0x8b, 0x57, 2, 0x87,
            0xf7, 0x2e, 0xff, 0x17,
        ]);
        d[48..56].copy_from_slice(&[56, 0, 1, 0, 57, 0, 2, 0]);
        d[64..72].copy_from_slice(&[72, 0, 1, 0, 73, 0, 2, 0]);
        let p = crate::discover::discover(&image(&d)).unwrap();
        assert_eq!(p.indirect[&27], Set::from([56, 57, 72, 73]));
    }

    #[test]
    fn follows_only_payloads_for_the_si_walker() {
        let mut d = vec![0xc3; 96];
        // MOV AX,CS:[BX+12]; JMP CS:[BX+10]. Two rows use a shared
        // handler. The other handler has an unrelated payload.
        d[..10].copy_from_slice(&[0x2e, 0x8b, 0x87, 12, 0, 0x2e, 0xff, 0xa7, 10, 0]);
        d[10..22].copy_from_slice(&[40, 0, 24, 0, 60, 0, 28, 0, 40, 0, 32, 0]);
        d[24..36].copy_from_slice(&[0x98, 0, 70, 0, 0, 0, 75, 0, 0x9c, 0, 80, 0]);
        // XCHG SI,AX; MOV SI,CS:[SI+2]; CALL 50; RET
        d[40..48].copy_from_slice(&[0x96, 0x2e, 0x8b, 0x74, 2, 0xe8, 2, 0]);
        d[50..52].copy_from_slice(&[0xff, 0xd6]);
        let p = crate::discover::discover(&image(&d)).unwrap();
        assert_eq!(p.indirect[&5], Set::from([40, 60]));
        assert_eq!(p.indirect[&50], Set::from([70, 80]));
        assert!(!p.code.contains_key(&75));
    }

    #[test]
    fn relocation_required_for_far_cs_slot() {
        let mut d = vec![0xc3; 64];
        d[..5].copy_from_slice(&[0x2e, 0xff, 0x1e, 8, 0]);
        d[8..12].copy_from_slice(&[7, 0, 2, 0]);
        let mut img = image(&d);
        assert!(crate::discover::discover(&img).unwrap().indirect.is_empty());
        img.relocs.insert(10);
        let p = crate::discover::discover(&img).unwrap();
        assert_eq!(p.indirect[&0], Set::from([39]));
    }

    #[test]
    fn relative_offsets_wrap_in_cs_and_need_a_terminator() {
        let mut d = vec![0; 40];
        d[24..31].copy_from_slice(&[1, 0xfc, 0xff, 2, 6, 0, 0]);
        assert_eq!(keyed(&d, 16, 24, true), Set::from([20, 30]));
        assert!(keyed(&d[..30], 16, 24, true).is_empty());
    }

    #[test]
    fn dispatch_table_stops_at_first_handler() {
        let mut d = vec![0xc3; 64];
        d[16..30].copy_from_slice(&[
            0xac, 0x8a, 0xd8, 0x32, 0xff, 0x2e, 0xff, 0xa7, 10, 0, 14, 0, 27, 0,
        ]);
        let mut img = image(&d);
        img.cs = 1;
        let p = crate::discover::discover(&img).unwrap();
        assert_eq!(p.indirect[&21], Set::from([30, 43]));
    }

    #[test]
    fn collects_multiple_ds_stores_to_same_slot() {
        let mut d = vec![0xc3; 40];
        d[..16].copy_from_slice(&[0xc7, 6, 8, 1, 24, 0, 0xc7, 6, 8, 1, 32, 0, 0xff, 0x16, 8, 1]);
        let p = crate::discover::discover(&image(&d)).unwrap();
        assert_eq!(p.indirect[&12], Set::from([24, 32]));
    }
}
