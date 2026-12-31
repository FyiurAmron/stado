//! Control transfers used by the manager and its 16-bit Microsoft C clients.
//! Keep the real CS for table reads and convert to decoder keys only after
//! choosing the section. Just like ordinary discovery, iterate until pointers
//! in newly reached code stop introducing additional functions.
use super::*;
use crate::{Code, Insn};
use Op::{Imm, Reg as R};

pub(super) fn entry(d: &[u8], p: usize) -> bool {
    let mut prev = &d[..p];
    while let Some(prefix) = prev.strip_suffix(&[0x90]) {
        prev = prefix;
    }
    p == 0
        || d[p..].starts_with(&[0x55, 0x8b, 0xec])
        || matches!(prev, [.., 0xcb | 0xc3] | [.., 0xca | 0xc2, _, 0])
}

fn get(d: &[u8], at: usize) -> Option<u16> {
    d.get(at..at + 2).map(|p| word(p, 0))
}

// Probe the CRT before its indirect edges have been discovered. A candidate
// must decode completely within the resident image, with 16-bit operands.
fn probe<const N: usize>(decoder: &Decoder, data: &[u8], mut at: usize) -> Option<[Insn; N]> {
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

fn mem(seg: Reg, base: Reg, disp: i64, width: u8) -> Op {
    Op::Mem {
        seg,
        base,
        index: Reg::Absent,
        disp,
        width,
    }
}

fn branch(i: &Insn, op: Opcode) -> Option<usize> {
    let [Imm(delta)] = i.ops[..] else { return None };
    if i.opcode != op {
        return None;
    }
    (i.at + i.bytes.len()).checked_add_signed(delta as isize)
}

// Follow the DOS version check to the allocation calculation. The segment
// subtracted from the PSP's allocation limit must itself be relocated.
fn group(m: &Manager, image: &Image, decoder: &Decoder) -> Option<usize> {
    use Opcode::*;
    use Reg::*;
    let d = &image.code[..m.resident];
    let [request, dos, version, jump] = probe(decoder, d, linear(m.entry))?;
    let startup = branch(&jump, Jae)?;
    let [base, limit, size] = probe(decoder, d, startup)?;
    let [R(DI), Imm(segment)] = base.ops[..] else {
        return None;
    };
    let [clear, psp, zero, stop] = probe(decoder, d, jump.at + jump.bytes.len())?;
    (request.opcode == Mov
        && request.ops == [R(AH), Imm(0x30)]
        && dos.opcode == Int
        && dos.ops == [Imm(0x21)]
        && version.opcode == Cmp
        && version.ops == [R(AL), Imm(2)]
        && clear.opcode == Xor
        && clear.ops == [R(AX), R(AX)]
        && psp.opcode == Push
        && psp.ops == [R(ES)]
        && zero.opcode == Push
        && zero.ops == [R(AX)]
        && stop.opcode == Retf
        && stop.ops.is_empty()
        && stop.at + stop.bytes.len() == startup
        && base.opcode == Mov
        && image.relocs.contains(&(limit.at - 2))
        && limit.opcode == Mov
        && limit.ops == [R(SI), mem(DS, Absent, 2, 2)]
        && size.opcode == Sub
        && size.ops == [R(SI), R(DI)])
    .then_some(linear((segment as u16, 0)))
}

// The two exit functions set different cleanup modes and converge on a
// common routine. Only accept that target if it terminates via DOS 4Ch.
fn exit_pair(decoder: &Decoder, body: &[u8], second: usize) -> Option<()> {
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
enum Selector {
    Driver,
    Printf,
}

// Recognize the selector feeding the CS-relative word table. The driver
// zero-extends AL; the printf state machine sign-extends a shifted byte.
fn selector(code: &Code, start: usize, at: usize) -> Option<Selector> {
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

// Check the callback search and registration in the discovered graph.
// The scan tests both pointer words and advances one record at a time.
// The full-array branch must skip all three writes.
// A busy AX leaves argument pointers in other registers: MOV CX,offset;
// MOV DX,segment; PUSH DX; PUSH CX. The pushes identify the halves.
fn pushed(code: &Code, high: &Insn, low: &Insn) -> bool {
    let (Some(R(seg)), Some(R(off))) = (high.ops.first(), low.ops.first()) else {
        return false;
    };
    let after = |i: &Insn| code.get(&(i.at + i.bytes.len()));
    let first = after(if low.at < high.at { high } else { low });
    let push = |i: Option<&Insn>, r| {
        i.is_some_and(|i| i.opcode == Opcode::Push && matches!(i.ops[..], [R(x)] if x == r))
    };
    low.opcode == Opcode::Mov
        && seg != off
        && push(first, *seg)
        && push(first.and_then(after), *off)
}

fn registration(code: &Code, at: usize) -> Option<(u16, u16)> {
    use Opcode::*;
    use Reg::*;
    let field = |disp, width| mem(CS, BX, disp, width);
    let has = |p, opcode, args: &[Op]| {
        code.get(&p).is_some_and(|i| {
            i.opcode == opcode
                && i.ops == args
                && i.prefixes.operand == crate::Size::Word
                && i.prefixes.address == crate::Size::Word
                && !i.prefixes.lock
                && i.prefixes.repeat == crate::Repeat::None
        })
    };
    let jumps = |p, op, dest| {
        code.get(&p)
            .is_some_and(|i| i.opcode == op && i.targets == [dest])
    };
    let scan = at.checked_sub(68)?;
    let [R(BX), Imm(start)] = code.get(&scan)?.ops[..] else {
        return None;
    };
    let [R(BX), Imm(end)] = code.get(&(at - 6))?.ops[..] else {
        return None;
    };
    (code[&scan].opcode == Mov
        && has(scan + 3, Mov, &[R(AX), field(0, 2)])
        && has(scan + 6, Or, &[R(AX), field(2, 2)])
        && jumps(scan + 10, Je, scan + 19)
        && has(scan + 12, Add, &[R(BX), Imm(6)])
        && jumps(scan + 15, Jmp, scan + 3)
        && code[&(at - 6)].opcode == Cmp
        && jumps(at - 2, Je, at + 14)
        && has(at, Mov, &[field(0, 2), R(DX)])
        && has(at + 3, Mov, &[field(2, 2), R(DS)])
        && has(at + 7, Pop, &[R(AX)])
        && has(at + 8, Mov, &[field(4, 1), R(AL)])
        && has(at + 12, Pop, &[R(BX)])
        && has(at + 13, Retf, &[]))
    .then_some((start as u16, end as u16))
}

pub(super) struct Flow<'a> {
    m: &'a Manager,
    image: &'a Image,
    decoder: &'a Decoder,
    dgroup: &'a [u8],
    indirect: BTreeSet<Site>,
    callbacks: BTreeSet<Site>,
    // CS-relative driver records copied to the default data segment.
    drivers: BTreeMap<(u16, u16), BTreeSet<u16>>,
    // Defer optional fields until we see the code that installs the driver.
    optional: BTreeMap<Site, u16>,
}

impl<'a> Flow<'a> {
    pub(super) fn new(m: &'a Manager, image: &'a Image, decoder: &'a Decoder) -> Self {
        let mut dgroup = &[][..];
        if let Some(group) = group(m, image, decoder) {
            for s in &m.sections {
                if s.flags & STARTUP != 0 && s.slot.contains(&group) {
                    dgroup = s.bytes.get(group - s.slot.start..).unwrap_or_default();
                }
            }
        }
        let mut f = Self {
            m,
            image,
            decoder,
            dgroup,
            indirect: BTreeSet::new(),
            callbacks: BTreeSet::new(),
            drivers: BTreeMap::new(),
            optional: BTreeMap::new(),
        };
        // Relocations in initialized data include function pointer tables.
        for s in &m.sections {
            if s.flags & STARTUP == 0 {
                continue;
            }
            for &r in &s.fixups {
                if r >= 2 && r + 2 <= s.bytes.len() {
                    f.callback(pointer(&s.bytes, r - 2));
                }
            }
        }
        f
    }

    fn callback(&mut self, addr: Address) {
        let source = Site {
            section: None,
            addr: self.m.entry,
        };
        for site in self.m.targets(source, addr) {
            let keys = self.m.keys(site.section);
            let at = self.m.key(site) - keys.start;
            let bytes = &self.image.code[keys];
            if self.m.gates.contains_key(&addr)
                || entry(bytes, at)
                || matches!(&bytes[at..], [0xb8, _, _, 0xcb, ..])
            {
                self.callbacks.insert(site);
            }
        }
    }

    // Microsoft C's optional debugger hooks are guarded by a null pointer
    // or a signature in DGROUP. Check the same branch at runtime.
    fn unused_hook(&self, i: &Insn) -> bool {
        if self.dgroup.is_empty() {
            return false;
        }
        let d = &self.image.code[..self.m.resident];
        let at = i.at;
        match (&d[..at], i.bytes.as_slice(), &d[at + i.bytes.len()..]) {
            ([.., 0x8b, 0x0e, l, h], [0xe3, 2], [0xff, 0xd1, ..]) => {
                get(self.dgroup, usize::from(u16::from_le_bytes([*l, *h]))) == Some(0)
            }
            ([.., 0x81, 0x3e, l, h, 0xd6, 0xd6], [0x75, 4], [0xff, 0x16, _, _, ..])
            | (
                [.., 0x81, 0x3e, l, h, 0xd6, 0xd6],
                [0x75, 7],
                [0x58, 0x50, 0x36, 0xff, 0x16, _, _, ..],
            ) => get(self.dgroup, usize::from(u16::from_le_bytes([*l, *h])))
                .is_some_and(|n| n != 0xd6d6),
            _ => false,
        }
    }

    // Startup failure terminates via a near function pointer with PUSH CS.
    // The following relocated word is the saved data segment, not code.
    fn exit(&self, site: Site, i: &Insn) -> Option<[u16; 2]> {
        let [0xff, 0x16, l, h] = i.bytes[..] else {
            return None;
        };
        let cs = site.addr.0;
        let at = i.at;
        let d = &self.image.code[..self.m.resident];
        if site.section.is_some()
            || cs != self.m.entry.0
            || !d[..at].ends_with(&[0xb8, 0xff, 0, 0x50, 0x0e])
            || !self.image.relocs.contains(&(at + 4))
        {
            return None;
        }
        let initial = get(self.dgroup, usize::from(u16::from_le_bytes([l, h])))?;
        let store = d[at.saturating_sub(64)..at]
            .windows(7)
            .find(|w| w.starts_with(&[0x36, 0xc7, 6, l, h]))?;
        let updated = word(store, 5);
        let body = d.get(linear((cs, updated))..linear((cs, updated)) + 128)?;
        exit_pair(
            self.decoder,
            body,
            usize::from(initial.checked_sub(updated)?),
        )?;
        Some([initial, updated])
    }

    pub(super) fn inspect(
        &mut self,
        site: Site,
        i: &mut Insn,
        plan: &mut Plan,
        pending: &mut Vec<Site>,
    ) -> Result<(), String> {
        let cs = site.addr.0;
        let key = i.at;
        let keys = self.m.keys(site.section);
        let d = &self.image.code[..keys.end];
        let before = &d[keys.start..key];
        // The array-full path ends by calling the manager's fatal error
        // routine, which tail-jumps through a relocated DOS exit handler.
        // Its return address would be the first callback record.
        if (self.m.base..self.m.resident).contains(&key)
            && before.ends_with(&[0x5b, 0xcb, 0x0e])
            && i.bytes == [0xe8, 0x34, 0]
        {
            let target = key + 3 + 0x34;
            if let Some([0x2e, 0xff, 0x2e, a, b]) = d.get(target + 38..target + 43) {
                let slot = linear((cs, u16::from_le_bytes([*a, *b])));
                if self.image.relocs.contains(&(slot + 2)) && slot + 4 <= self.m.resident {
                    let dest = linear(pointer(d, slot));
                    if d[..self.m.resident]
                        .get(dest..dest + 83)
                        .is_some_and(|body| body.ends_with(&[0xb8, 1, 0x4c, 0xcd, 0x21]))
                    {
                        i.fallthrough = false;
                    }
                }
            }
        }
        let mut root = |off| {
            let handler = Site {
                addr: (cs, off),
                ..site
            };
            pending.push(handler);
            if let Some(target) = self.m.cs_key(site, off, 1) {
                plan.roots.insert(target);
            }
        };
        if site.section.is_none() && i.bytes == [0xcd, 0x33] {
            if let Some(handler) = crate::vectors::mouse(self.decoder, self.image, cs, key) {
                if linear(handler) >= self.m.resident {
                    return Err("RTLink/Plus: nonresident mouse callback".into());
                }
                root(handler.1);
                plan.mouse.insert(handler);
                plan.irq = true;
            }
        }
        if i.bytes == [0xcd, 0x21] {
            if let [.., 0xb0, n, 0xb4, 0x25, 0xba, l, h]
            | [.., 0x0e, 0x1f, 0xb8, n, 0x25, 0xba, l, h] = before
            {
                root(u16::from_le_bytes([*l, *h]));
                plan.irq |= crate::vectors::irq(*n);
            }
            if matches!(before, [.., 0xb8, _, 0x4c]) {
                i.fallthrough = false;
            }
        }
        // A far handler passed as MOV AX,offset; PUSH CS; PUSH AX.
        if i.bytes == [0x50] {
            // The decompressor passes its refill callback in the reverse
            // order: PUSH CS; MOV AX,offset; PUSH AX.
            if let [.., 0x0e, 0xb8, l, h] = before {
                let off = u16::from_le_bytes([*l, *h]);
                if (self.m.base..self.m.resident).contains(&key)
                    && d.get(linear((cs, off))..self.m.resident)
                        .is_some_and(|s| s.starts_with(&[0x55, 0x8b, 0xec]))
                {
                    self.callback((cs, off));
                }
            }
            if let [.., 0xb8, l, h, 0x0e] = before {
                let off = u16::from_le_bytes([*l, *h]);
                if self
                    .m
                    .cs_key(site, off, 4)
                    .is_some_and(|p| d[p..].starts_with(&[0x1e, 0x50, 0x53, 0xb8]))
                {
                    root(off);
                    plan.irq = true;
                }
            }
        }
        // Manager registers an exit handler in DS:DX with DS=CS.
        if i.opcode == Opcode::Lcall && cs == self.image.cs {
            if let [.., 0xb0, 1, 0xba, l, h] = before {
                root(u16::from_le_bytes([*l, *h]));
            }
        }
        if site.section.is_none()
            && cs == self.m.entry.0
            && i.opcode.conditional()
            && self.unused_hook(i)
        {
            i.fallthrough = false;
            plan.guarded.insert(key, true);
        }
        if i.bytes == [0xe3, 2] && d[key + 2..].starts_with(&[0xff, 0xe1]) {
            if let [.., 0x8b, 0x0e, l, h] = before {
                let slot = u16::from_le_bytes([*l, *h]);
                if get(self.dgroup, usize::from(slot)) == Some(0) {
                    self.optional.insert(site, slot);
                    plan.guarded.insert(key, true);
                    i.fallthrough = false;
                }
            }
        }
        if !(i.opcode.is_call() || i.opcode.is_jump())
            || !matches!(i.ops.as_slice(), [Op::Reg(_) | Op::Mem { .. }])
        {
            return Ok(());
        }
        if let Some(dests) = self.exit(site, i) {
            i.fallthrough = false;
            for off in dests {
                root(off);
                plan.indirect
                    .entry(key)
                    .or_default()
                    .insert(linear((cs, off)));
            }
            return Ok(());
        }
        self.indirect.insert(site);
        self.driver_records(site, i)?;
        Ok(())
    }

    fn driver_records(&mut self, site: Site, i: &Insn) -> Result<(), String> {
        // MOV SI,[SI+index]; PUSH CS; CALL CS:[SI+10]; save DS,
        // then REP MOVSW copies that selected CS record to SS:DI.
        if site.section.is_some() || i.bytes != [0x2e, 0xff, 0x54, 10] {
            return Ok(());
        }
        let d = &self.image.code[..self.m.resident];
        let [.., 0xd1, 0xe6, 0x8b, 0xb4, l, h, 0x0e] = &d[..i.at] else {
            return Ok(());
        };
        let [0x1e, 0x0e, 0x1f, 0xb9, n, 0, 0xbf, a, b, 0x16, 7, 0xf3, 0xa5, 0x1f, ..] =
            &d[i.at + 4..]
        else {
            return Ok(());
        };
        let table = usize::from(u16::from_le_bytes([*l, *h]));
        let dest = u16::from_le_bytes([*a, *b]);
        let cs = site.addr.0;
        let err = "RTLink/Plus: invalid near driver table";
        for index in 1..=usize::from(get(self.dgroup, table).ok_or(err)?) {
            let record = get(self.dgroup, table + index * 2).ok_or(err)?;
            if record == 0 {
                continue;
            }
            let at = self
                .m
                .cs_key(site, record, usize::from(*n) * 2)
                .ok_or(err)?;
            if get(d, at) != Some(index as u16) {
                return Err(err.into());
            }
            for off in (8..u16::from(*n) * 2).step_by(2) {
                let ip = get(d, at + usize::from(off)).ok_or(err)?;
                let choices = self
                    .drivers
                    .entry((cs, dest.checked_add(off).ok_or(err)?))
                    .or_default();
                if ip != 0 {
                    choices.insert(ip);
                    if matches!(off, 8 | 10) {
                        self.drivers.entry((cs, off)).or_default().insert(ip);
                    }
                }
            }
        }
        Ok(())
    }

    fn near(&self, site: Site, i: &Insn, plan: &Plan) -> Result<BTreeSet<u16>, String> {
        let (cs, ip) = site.addr;
        let Range { start, end } = self.m.keys(site.section);
        let d = &self.image.code[..end];
        let prior = &d[start..i.at];
        let mut result = BTreeSet::new();
        let group = match &i.bytes[..] {
            [0x2e, 0xff, 0x54 | 0x57, field] => Some(u16::from(*field)),
            [0xff, 0x16 | 0x26, l, h] => Some(u16::from_le_bytes([*l, *h])),
            [0xff, 0xe1] => match prior {
                [.., 0x8b, 0x0e, l, h, 0xe3, 2] => Some(u16::from_le_bytes([*l, *h])),
                _ => None,
            },
            _ => None,
        };
        if let Some(slot) = group {
            if let Some(choices) = self.drivers.get(&(cs, slot)) {
                result.extend(choices);
            }
        }
        if let [0x2e, 0xff, 0xa7, l, h] = i.bytes[..] {
            let disp = u16::from_le_bytes([l, h]);
            let count = match prior {
                [.., 0x3d, n, 0, 0x77, _, 0xd1, 0xe0, 0x93]
                | [.., 0x3d, n, 0, 0x76, 3, 0xe9, _, _, 0xd1, 0xe0, 0x93] => usize::from(*n) + 1,
                // The selector is already a byte offset into a word table.
                [.., 0xd3, 0xe8, 0x3d, n, 0, 0x76, 3, 0xe9, _, _, 0x93] => usize::from(*n) / 2 + 1,
                // Driver API: AL selects a handler, and the first case
                // immediately follows the inline table.
                _ if ip.checked_add(5) == Some(disp)
                    && selector(&plan.code, start, i.at) == Some(Selector::Driver) =>
                {
                    usize::from(
                        get(d, i.at + 5)
                            .and_then(|end| end.checked_sub(disp))
                            .filter(|n| n % 2 == 0 && *n <= 512)
                            .ok_or("invalid driver switch extent")?,
                    ) / 2
                }
                // Microsoft printf state machine: table of eight states
                // immediately preceding the function prologue.
                _ if selector(&plan.code, start, i.at) == Some(Selector::Printf)
                    && self
                        .m
                        .cs_key(site, disp, 19)
                        .is_some_and(|p| d[p + 16..].starts_with(&[0x55, 0x8b, 0xec])) =>
                {
                    8
                }
                _ => return Ok(result),
            };
            let err = "RTLink/Plus: invalid near switch table";
            let table = self.m.cs_key(site, disp, count * 2).ok_or(err)?;
            for j in 0..count {
                let p = table + 2 * j;
                if self
                    .image
                    .relocs
                    .range(p.saturating_sub(1)..p + 2)
                    .next()
                    .is_some()
                {
                    return Err(err.into());
                }
                result.insert(get(d, p).ok_or(err)?);
            }
        }
        // Two inner loops selected by MOV BX,offset; CMP [BP+6],0;
        // JE common; MOV BX,other; JMP common; ... JMP BX.
        if i.bytes == [0xff, 0xe3] {
            // SHL BX,1; AND BL,7; MOV BX,CS:[BX+table]. Four drawing
            // operations, optionally specialized by later MOV BX,offsets.
            if let Some((&p, load)) = plan
                .code
                .range(start.max(i.at.saturating_sub(128))..i.at)
                .rev()
                .find(|(&p, j)| {
                    d[start..p].ends_with(&[0xd1, 0xe3, 0x80, 0xe3, 7])
                        && j.bytes.starts_with(&[0x2e, 0x8b, 0x9f])
                })
            {
                let table = self
                    .m
                    .cs_key(site, word(&load.bytes, 3), 8)
                    .ok_or("invalid driver operation table")?;
                for n in 0..4 {
                    result.insert(get(d, table + n * 2).ok_or("invalid driver operation table")?);
                }
                for j in plan.code.range(p..table.max(p)).map(|(_, j)| j) {
                    if let [0xbb, l, h] = j.bytes[..] {
                        let destination = u16::from_le_bytes([l, h]);
                        if self
                            .m
                            .cs_key(site, destination, 1)
                            .is_some_and(|key| (p..table).contains(&key))
                        {
                            result.insert(destination);
                        }
                    }
                }
            }
            for w in d[start.max(i.at.saturating_sub(128))..i.at].windows(14) {
                if let [0xbb, _, _, 0x83, 0x7e, 6, 0, 0x74, a, 0xbb, _, _, 0xeb, b] = w {
                    if a.checked_sub(5) == Some(*b) {
                        result.extend([word(w, 1), word(w, 10)]);
                    }
                }
            }
        }
        Ok(result)
    }

    fn far(&self, site: Site, i: &Insn, plan: &Plan, visited: &BTreeSet<Site>) -> BTreeSet<Site> {
        let cs = site.addr.0;
        let d = &self.image.code;
        let at = i.at;
        let mut result = BTreeSet::new();
        let mut pointer_at = |p: usize| {
            if self.image.relocs.contains(&(p + 2)) && p + 4 <= d.len() {
                result.extend(self.m.targets(site, pointer(d, p)));
            }
        };
        match &i.bytes[..] {
            // Error handler loaded by the manager's LES SI,[pointer].
            [0x26, 0xff, 0x2c] if site.section.is_none() && cs == self.image.cs => {
                if let [0xc4, 0x36, l, h, 0xc3] = d[self.m.base + 0x96a..self.m.base + 0x96f] {
                    let slot = linear((cs, u16::from_le_bytes([l, h])));
                    if slot + 4 <= self.m.resident && self.image.relocs.contains(&(slot + 2)) {
                        let dest = linear(pointer(d, slot));
                        if dest + 4 <= self.m.resident {
                            pointer_at(dest);
                        }
                    }
                }
            }
            [0x2e, 0xff, 0x2e, l, h] => {
                if let Some(p) = self.m.cs_key(site, u16::from_le_bytes([*l, *h]), 4) {
                    pointer_at(p);
                }
            }
            // A far return address saved by POP [slot]; POP [slot+2].
            [0xff, 0x2e, l, h] => {
                let slot = u16::from_le_bytes([*l, *h]);
                for j in plan
                    .code
                    .values()
                    .filter(|j| j.opcode == Opcode::Pop && j.bytes == [0x8f, 6, *l, *h])
                {
                    let Some([0x8f, 6, a, b]) = plan.code.get(&(j.at + 4)).map(|k| &k.bytes[..])
                    else {
                        continue;
                    };
                    if u16::from_le_bytes([*a, *b]) != slot.wrapping_add(2) {
                        continue;
                    }
                    for call in plan.code.values().filter(|c| {
                        c.opcode.is_call() && c.fallthrough && c.targets.contains(&j.at)
                    }) {
                        // The saved CS and bank belong to the caller. Its
                        // continuation is already a root of the direct walk.
                        let resume = call.at + call.bytes.len();
                        result.extend(visited.iter().copied().filter(|&s| self.m.key(s) == resume));
                    }
                }
                if result.is_empty() && !self.dgroup.is_empty() {
                    result.extend(&self.callbacks);
                }
            }
            // Large-model callbacks pass through stack arguments and copied
            // records. As for Borland C, keep the full set of address-taken
            // functions. PUSHF + LCALL chains are handled by seam::analyze.
            _ if i.opcode == Opcode::Lcall
                && !plan
                    .code
                    .get(&at.wrapping_sub(1))
                    .is_some_and(|j| j.opcode == Opcode::Pushf)
                && !self.dgroup.is_empty() =>
            {
                result.extend(&self.callbacks)
            }
            _ => {}
        }
        result
    }

    pub(super) fn resolve(
        &mut self,
        plan: &mut Plan,
        visited: &BTreeSet<Site>,
        pending: &mut Vec<Site>,
    ) -> Result<(), String> {
        // The large model also forms pointers by paired immediate MOVs
        // (DX:AX or adjacent words of a stored far pointer).
        for &r in &self.image.relocs {
            let Some((_, high)) = plan.code.range(..=r).next_back() else {
                continue;
            };
            if high.at + high.bytes.len() != r + 2 || high.opcode != Opcode::Mov {
                continue;
            }
            let Some(Op::Imm(s)) = high.ops.last() else {
                continue;
            };
            let prev = plan
                .code
                .range(..high.at)
                .next_back()
                .map(|(_, i)| i)
                .filter(|i| i.at + i.bytes.len() == high.at);
            let next = plan.code.get(&(r + 2));
            for low in [prev, next].into_iter().flatten() {
                if crate::pointers::paired(high, low) || pushed(&plan.code, high, low) {
                    if let Some(Op::Imm(p)) = low.ops.last() {
                        self.callback((*s as u16, *p as u16));
                    }
                }
            }
        }
        let mut roots = BTreeSet::new();
        for &site in &self.indirect {
            let key = self.m.key(site);
            let i = &plan.code[&key];
            let targets = match i.opcode {
                Opcode::Lcall | Opcode::Ljmp => self.far(site, i, plan, visited),
                _ => self
                    .near(site, i, plan)?
                    .into_iter()
                    .map(|off| Site {
                        addr: (site.addr.0, off),
                        ..site
                    })
                    .collect(),
            };
            for dest in targets {
                if let Some(s) = dest.section {
                    if !self.m.sections[s].contains_code(dest.addr) {
                        return Err(format!("RTLink/Plus: indirect outside section at {key:#x}"));
                    }
                }
                let k = self.m.key(dest);
                plan.indirect.entry(key).or_default().insert(k);
                plan.roots.insert(k);
                roots.insert(dest);
            }
        }
        pending.extend(roots.difference(visited));
        // A non-null driver field has a second path through JMP CX. A null
        // field may be excluded only if every record leaves it null. Repeat
        // this check after discovering each batch of indirect destinations.
        for (&site, &slot) in &self.optional {
            let (cs, ip) = site.addr;
            let key = self.m.key(site);
            if self.drivers.get(&(cs, slot)).is_some_and(|v| !v.is_empty())
                && plan.guarded.remove(&key).is_some()
            {
                plan.code.get_mut(&key).unwrap().fallthrough = true;
                pending.push(Site {
                    addr: (cs, ip.checked_add(2).ok_or("wrapping driver branch")?),
                    ..site
                });
            }
        }
        if pending.is_empty()
            && self
                .optional
                .iter()
                .any(|(s, &slot)| !self.drivers.contains_key(&(s.addr.0, slot)))
        {
            return Err("RTLink/Plus: unresolved optional driver field".into());
        }
        Ok(())
    }

    pub(super) fn check_stores(&self, plan: &mut Plan) -> Result<(), String> {
        // The manager's callback array is a sequence of six-byte records.
        // Verify the entire writable interval misses code and enforce the
        // array bounds at every store, even if a damaged terminator is read.
        for (&at, i) in plan.code.range(self.m.base..self.m.resident) {
            if i.opcode != Opcode::Mov || i.prefixes.segment != Reg::CS {
                continue;
            }
            let Some((start, end)) = registration(&plan.code, at) else {
                continue;
            };
            if end <= start || (end - start) % 6 != 0 {
                continue;
            }
            let Some(segments) = plan.cs_at.get(&at) else {
                continue;
            };
            let mut guards = Vec::new();
            for &cs in segments {
                let cs = u16::try_from(cs).map_err(|_| "RTLink/Plus: invalid callback segment")?;
                let first = linear((cs, start));
                let last = linear((cs, end));
                if last > self.m.resident
                    || plan
                        .code
                        .range(first.saturating_sub(14)..last)
                        .any(|(&p, j)| p + j.bytes.len() > first)
                {
                    return Err("RTLink/Plus: callback array overlaps code".into());
                }
                guards.push(format!("sregs[CS] == {}", cs.wrapping_add(LOAD)));
            }
            for key in [at, at + 3, at + 8] {
                let j = plan.code.get(&key).ok_or("incomplete callback store")?;
                let body = crate::lower::lower(&reloc::patch(self.image, j)?)
                    .ok_or("invalid callback store")?;
                let allowed = guards.join(" || ");
                let max = end - 6;
                plan.seams.insert(
                    key,
                    format!(
                        "if (!({allowed}) || wregs[BX] < {start} || wregs[BX] > {max} || \
                     (wregs[BX]-{start})%6) tpc_trap(\"RTLink callback array\", {key}); {body}"
                    ),
                );
            }
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn driver_index_requires_zero_extension_in_the_same_section() {
        let decoder = Decoder::new(false).unwrap();
        let ops = probe::<3>(&decoder, &[0x89, 0xc3, 0x28, 0xff, 0xd1, 0xe3], 0).unwrap();
        let mut code: Code = ops.into_iter().map(|i| (i.at, i)).collect();
        assert!(selector(&code, 0, 6) == Some(Selector::Driver));
        assert!(selector(&code, 1, 6).is_none());
        code.get_mut(&2).unwrap().ops[1] = R(Reg::BL);
        assert!(selector(&code, 0, 6).is_none());
    }

    #[test]
    fn pushed_pointer_halves_may_use_any_registers() {
        let decoder = Decoder::new(false).unwrap();
        let pair = |bytes: &[u8; 8]| {
            let ops = probe::<4>(&decoder, bytes, 0).unwrap();
            let code: Code = ops.into_iter().map(|i| (i.at, i)).collect();
            pushed(&code, &code[&3], &code[&0])
        };
        assert!(pair(&[0xb9, 1, 0, 0xba, 2, 0, 0x52, 0x51]));
        assert!(pair(&[0xba, 1, 0, 0xbb, 2, 0, 0x53, 0x52]));
        // Offset pushed first, or an unrelated second argument.
        assert!(!pair(&[0xb9, 1, 0, 0xba, 2, 0, 0x51, 0x52]));
        assert!(!pair(&[0xb9, 1, 0, 0xba, 2, 0, 0x52, 0x50]));
    }
}
