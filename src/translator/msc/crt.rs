//! Microsoft C runtime paths shared by MZ and RTLink discovery.
use super::{linear, word, BTreeMap, BTreeSet, Code, Decoder, Imm, Insn, Op, Opcode, Reg, R};
// Probe the CRT before its indirect edges have been discovered. A candidate
// must decode completely within the resident image, with 16-bit operands.
pub(crate) fn probe<const N: usize>(
    decoder: &Decoder,
    data: &[u8],
    mut at: usize,
) -> Option<[Insn; N]> {
    let mut run = Vec::with_capacity(N);
    for _ in 0..N {
        let i = decoder.decode(data, at)?;
        if i.prefixes != Default::default() {
            return None;
        }
        at += i.bytes.len();
        run.push(i);
    }
    run.try_into().ok()
}

pub(crate) fn mem(seg: Reg, base: Reg, disp: i64, width: u8) -> Op {
    Op::Mem {
        seg,
        base,
        index: Reg::Absent,
        disp,
        width,
    }
}

pub(crate) fn branch(i: &Insn, op: Opcode) -> Option<usize> {
    let [Imm(delta)] = i.ops[..] else { return None };
    if i.opcode != op {
        return None;
    }
    (i.at + i.bytes.len()).checked_add_signed(delta as isize)
}

// The two exit functions set different cleanup modes and converge on a
// common routine. Only accept that target if it terminates via DOS 4Ch.
pub(crate) fn exit_pair(decoder: &Decoder, body: &[u8], second: usize) -> Option<()> {
    use Opcode::*;
    use Reg::*;
    let path = |at, cleanup| {
        let [save, frame, mode, jump] = probe(decoder, body, at)?;
        let selects_mode = if cleanup {
            mode.opcode == Mov && mode.ops == [R(CX), Imm(1)]
        } else {
            mode.opcode == Xor && mode.ops == [R(CX), R(CX)]
        };
        if save.opcode != Push
            || save.ops != [R(BP)]
            || frame.opcode != Mov
            || frame.ops != [R(BP), R(SP)]
            || !selects_mode
        {
            return None;
        }
        Some((jump.at + jump.bytes.len(), branch(&jump, Jmp)?))
    };
    let (end, common) = path(0, false)?;
    let (after, other) = path(second, true)?;
    if end != second || other != common || common < after {
        return None;
    }
    for (n, pair) in body.get(common..)?.windows(2).enumerate() {
        if pair != [0xcd, 0x21] || n < 9 {
            continue;
        }
        let at = common + n;
        let Some([test, skip, status, service]) = probe(decoder, body, at - 9) else {
            continue;
        };
        if test.opcode == Or
            && test.ops == [R(AH), R(AH)]
            && branch(&skip, Jne) == Some(at + 2)
            && status.opcode == Mov
            && status.ops == [R(AX), mem(SS, BP, 6, 2)]
            && service.opcode == Mov
            && service.ops == [R(AH), Imm(0x4c)]
            && service.at + service.bytes.len() == at
        {
            return Some(());
        }
    }
    None
}

#[derive(PartialEq, Eq)]
pub(crate) enum Selector {
    Driver,
    Printf,
}

// Recognize the selector feeding the CS-relative word table. The driver
// zero-extends AL; the printf state machine sign-extends a shifted byte.
pub(crate) fn selector(code: &Code, start: usize, at: usize) -> Option<Selector> {
    use Opcode::*;
    use Reg::*;
    let has = |back, opcode, ops: &[Op]| {
        at.checked_sub(back)
            .filter(|&p| p >= start)
            .and_then(|p| code.get(&p))
            .is_some_and(|i| i.opcode == opcode && i.ops == ops && i.prefixes == Default::default())
    };
    if !has(2, Shl, &[R(BX), Imm(1)]) {
        return None;
    }
    if has(6, Mov, &[R(BX), R(AX)]) && has(4, Sub, &[R(BH), R(BH)]) {
        return Some(Selector::Driver);
    }
    if at - start < 13 {
        return None;
    }
    let [Op::Mem { disp, .. }, _] = code.get(&(at - 8))?.ops[..] else {
        return None;
    };
    (code.get(&(at - 13))?.opcode == Xlatb
        && has(12, Inc, &[R(CL)])
        && has(10, Shr, &[R(AL), R(CL)])
        && has(8, Mov, &[mem(SS, BP, disp, 1), R(AL)])
        && has(5, Cbw, &[])
        && has(4, Mov, &[R(BX), R(AX)]))
    .then_some(Selector::Printf)
}

// The runtime tests null pointers and debugger signatures before calling
// optional hooks. Emit a guard so a changed decision cannot enter data.
pub(crate) fn startup(
    d: &[u8],
    relocs: &BTreeSet<usize>,
    decoder: &Decoder,
    data_segment: &[u8],
    cs: u16,
    i: &mut Insn,
    guarded: &mut BTreeMap<usize, bool>,
) -> Option<[u16; 2]> {
    if data_segment.is_empty() {
        return None;
    }
    let at = i.at;
    let prior = &d[..at];
    let after = &d[at + i.bytes.len()..];
    let data = |a, b| word(data_segment, usize::from(u16::from_le_bytes([a, b])));
    let skip = match (prior, i.bytes.as_slice(), after) {
        ([.., 0x8b, 0x0e, l, h], [0xe3, 2], [0xff, 0xd1, ..]) => data(*l, *h) == Some(0),
        ([.., 0x8b, 0x0e, l, h], [0xe3, 4], [0xff, 0x2e, a, b, ..]) => {
            u16::from_le_bytes([*a, *b]).checked_add(2) == Some(u16::from_le_bytes([*l, *h]))
                && data(*l, *h) == Some(0)
        }
        (
            [.., 0x81, 0x3e, l, h, 0xd6, 0xd6],
            [0x75, 7],
            [0xbb, 0xff, 0xff, 0xff, 0x16, _, _, ..],
        )
        | ([.., 0x81, 0x3e, l, h, 0xd6, 0xd6], [0x75, 4], [0xff, 0x16, _, _, ..])
        | (
            [.., 0x81, 0x3e, l, h, 0xd6, 0xd6],
            [0x75, 7],
            [0x58, 0x50, 0x36, 0xff, 0x16, _, _, ..],
        ) => data(*l, *h).is_some_and(|v| v != 0xd6d6),
        _ => false,
    };
    if skip {
        i.fallthrough = false;
        guarded.insert(at, true);
    }
    if let ([.., 0xa1, a, b, 0x40], [0x75, 5], [0x33, 0xc0, 0xe9, _, _, 0xff, 0x2e, l, h, ..]) =
        (prior, i.bytes.as_slice(), after)
    {
        let p = usize::from(u16::from_le_bytes([*l, *h]));
        if (a, b) == (l, h) && data_segment.get(p..p + 4) == Some(&[255; 4]) {
            guarded.insert(at, false);
        }
    }
    let [0xff, 0x16, l, h] = i.bytes[..] else {
        return None;
    };
    if !prior.ends_with(&[0xb8, 0xff, 0, 0x50, 0x0e]) || !relocs.contains(&(at + 4)) {
        return None;
    }
    let store = prior[at.saturating_sub(64)..]
        .windows(7)
        .find(|s| s.starts_with(&[0x36, 0xc7, 6, l, h]))?;
    let updated = word(store, 5)?;
    let initial = data(l, h)?;
    let start = linear((cs, updated));
    exit_pair(
        decoder,
        d.get(start..start + 128)?,
        usize::from(initial.checked_sub(updated)?),
    )?;
    i.fallthrough = false;
    Some([initial, updated])
}
