//! Static recursive descent in the unrelocated load module. Decode once per
//! byte offset but propagate edges once per CS:IP: aliases can wrap differently.

use crate::vectors;
use crate::{Code, Image, Insn, Op, Opcode, Plan, Reg};
use capstone::arch::x86::ArchMode;
use capstone::prelude::*;
use std::collections::{BTreeMap, BTreeSet};

pub(crate) type Address = (u16, u16);
type Targets = BTreeMap<usize, BTreeSet<usize>>;

pub(crate) fn linear((seg, ip): Address) -> usize {
    usize::from(seg) * 16 + usize::from(ip)
}

/// The decoder, for passes that must probe bytes outside the graph.
pub(crate) struct Decoder {
    cs: Capstone,
    link: bool,
}

impl Decoder {
    pub(crate) fn new(link: bool) -> Result<Self, String> {
        let cs = Capstone::new()
            .x86()
            .mode(ArchMode::Mode16)
            .detail(true)
            .build()
            .map_err(|e| format!("Capstone x86/16 decoder: {e}"))?;
        Ok(Self { cs, link })
    }

    pub(crate) fn decode(&self, data: &[u8], at: usize) -> Option<Insn> {
        let mut i = decode(&self.cs, data, at)?;
        // Microsoft LINK's handler consumes a byte and a little-endian word
        // from the saved return address. Only do this for numbered MZ overlays.
        if self.link && i.bytes == [0xcd, 0x3f] {
            i.bytes.extend_from_slice(data.get(at + 2..at + 5)?);
        }
        Some(i)
    }

    /// Probe a short run of ordinary 16-bit instructions outside the graph.
    pub(crate) fn sequence<const N: usize>(&self, data: &[u8], mut at: usize) -> Option<[Insn; N]> {
        let mut run = Vec::with_capacity(N);
        for _ in 0..N {
            let i = self.decode(data, at)?;
            if i.prefixes != Default::default() {
                return None;
            }
            at += i.bytes.len();
            run.push(i);
        }
        run.try_into().ok()
    }
}

pub(crate) fn link_call(i: &Insn) -> Option<(u8, u16)> {
    let &[0xcd, 0x3f, number, lo, hi] = i.bytes.as_slice() else {
        return None;
    };
    Some((number, u16::from_le_bytes([lo, hi])))
}

fn in_segment(seg: u16, at: usize) -> Option<Address> {
    let ip = at.checked_sub(linear((seg, 0)))?;
    Some((seg, ip.try_into().ok()?))
}

// Borland and Microsoft linkers turn WAIT+ESC pairs into interrupts for the
// x87 emulator. Return an equivalent x87 encoding for the decoder. It is one
// byte shorter than the original because the WAIT is dropped.
pub(crate) fn emulated(data: &[u8]) -> Option<Vec<u8>> {
    let (&[0xcd, n], rest) = data.split_first_chunk()? else {
        return None;
    };
    let mut out = match n {
        0x34..=0x3b => vec![n + 0xa4],
        // The top bits of the ESC byte select the segment override.
        0x3c => {
            let esc = *rest.first()?;
            if !matches!(esc & 0x3f, 0x18..=0x1f) {
                return None;
            }
            vec![[0x3e, 0x36, 0x2e, 0x26][usize::from(esc >> 6)], esc | 0xc0]
        }
        _ => return None,
    };
    out.extend(&rest[usize::from(n == 0x3c)..]);
    Some(out)
}

fn decode(cs: &Capstone, data: &[u8], at: usize) -> Option<Insn> {
    if at >= data.len() {
        return None;
    }
    let data = &data[..data.len().min(at + 15)];
    let special = |opcode, len, ops| Insn {
        at,
        bytes: data[at..at + len].to_vec(),
        opcode,
        prefixes: Default::default(),
        ops,
        targets: Vec::new(),
        fallthrough: true,
        control: false,
    };
    match &data[at..] {
        [0xcd, 0x3d, ..] => return Some(special(Opcode::Wait, 2, vec![])),
        [0xcd, 0x3e, function, 0x90, ..] => {
            let ops = vec![Op::Imm((*function).into())];
            return Some(special(Opcode::Fshortcut, 4, ops));
        }
        _ => {}
    }
    if let Some(bytes) = emulated(&data[at..]) {
        let mut i = decode_x86(cs, &bytes, 0)?;
        let len = i.bytes.len() + 1;
        i.at = at;
        i.bytes = data[at..at + len].to_vec();
        return Some(i);
    }
    decode_x86(cs, data, at)
}

// Decode operands even when lowering is unavailable. In particular, x87
// memory operands can exceed two bytes.
fn decode_x86(cs: &Capstone, data: &[u8], at: usize) -> Option<Insn> {
    let raw = cs.disasm_count(&data[at..], 0, 1).ok()?;
    let insn = raw.first()?;
    let bytes = insn.bytes();
    let (opcode, prefixes, body) = crate::x86::decode(insn.id(), bytes)?;
    // Capstone reports absolute near destinations and its far immediate
    // formatting varies by value. Read both directly from their encodings.
    let ops = match body {
        [0x9a | 0xea, a, b, c, d] => vec![
            Op::Imm(u16::from_le_bytes([*c, *d]).into()),
            Op::Imm(u16::from_le_bytes([*a, *b]).into()),
        ],
        [0x70..=0x7f | 0xe0..=0xe3 | 0xeb, d] => vec![Op::Imm((*d as i8).into())],
        [0xe8 | 0xe9, a, b] | [0x0f, 0x80..=0x8f, a, b] => {
            vec![Op::Imm(i16::from_le_bytes([*a, *b]).into())]
        }
        _ => {
            let detail = cs.insn_detail(insn).ok()?;
            let arch = detail.arch_detail();
            let pointer = matches!(
                opcode,
                Opcode::Les
                    | Opcode::Lds
                    | Opcode::Lfs
                    | Opcode::Lgs
                    | Opcode::Lss
                    | Opcode::Lcall
                    | Opcode::Ljmp
            );
            arch.x86()?
                .operands()
                .map(|op| {
                    let mut op = crate::operand::decode(op, pointer)?;
                    // Capstone reports only the first dword of the x87 state.
                    if let (Opcode::Fnsave | Opcode::Frstor, Op::Mem { width, .. }) =
                        (opcode, &mut op)
                    {
                        *width = 94;
                    }
                    Some(op)
                })
                .collect::<Option<_>>()?
        }
    };
    let terminal = opcode.terminal()
        || body == [0xcd, 0x20]
        // TPC's exit is immediately followed by an inline option table.
        || (body == [0xcd, 0x21] && (data[..at].ends_with(&[0xb4, 0x4c])
            || matches!(data[..at], [.., 0xb4, 0x4c, 0x8a, 0x46, 2 | 4])));
    Some(Insn {
        at,
        bytes: bytes.to_vec(),
        opcode,
        prefixes,
        ops,
        targets: Vec::new(),
        fallthrough: !terminal,
        control: opcode.control(),
    })
}

pub(crate) fn direct(i: &Insn, next: Address) -> Option<Address> {
    if i.prefixes.operand == crate::Size::Dword {
        return None; // EIP displacements and 48-bit pointers
    }
    match (i.opcode, i.ops.as_slice()) {
        (Opcode::Lcall | Opcode::Ljmp, [Op::Imm(s), Op::Imm(p)]) => Some((*s as u16, *p as u16)),
        (m, [Op::Imm(d)]) if m.conditional() || m == Opcode::Jmp || m == Opcode::Call => {
            Some((next.0, next.1.wrapping_add(*d as u16)))
        }
        _ => None,
    }
}

// Pascal's Halt clears the error address, reloads DS and saves the exit
// code. Only suppress a return root if all paths through this routine
// stay local until DOS termination. Treat nested calls as returning.
fn pascal_exit(cs: &Capstone, image: &Image, entry: Address) -> bool {
    let start = linear(entry);
    if image.code.get(start..start + 5) != Some(&[0x33, 0xc9, 0x33, 0xdb, 0xba])
        || image.code.get(start + 7..start + 11) != Some(&[0x8e, 0xda, 0xfb, 0xa3])
        || !image.relocs.contains(&(start + 5))
    {
        return false;
    }
    let mut pending = vec![entry];
    let mut seen = BTreeSet::new();
    let mut exits = false;
    while let Some(addr @ (seg, ip)) = pending.pop() {
        if !seen.insert(ip) {
            continue;
        }
        let at = linear(addr);
        let Some(bytes) = image.code.get(at..) else {
            return false;
        };
        if bytes.starts_with(&[0xb4, 0x4c, 0xcd, 0x21]) && ip <= 0xfffc {
            exits = true;
            continue;
        }
        // ExitProc is invoked with a synthetic far return address.
        // MOV AX,resume; PUSH CS; PUSH AX; PUSH ES; PUSH BX; RETF
        if let [0xb8, lo, hi, 0x0e, 0x50, 0x06, 0x53, 0xcb, ..] = bytes {
            if ip > 0xfff8 || image.relocs.range(at..at + 8).next().is_some() {
                return false;
            }
            pending.push((seg, u16::from_le_bytes([*lo, *hi])));
            continue;
        }
        let Some(i) = decode(cs, &image.code, at) else {
            return false;
        };
        let Some(next_ip) = ip.checked_add(i.bytes.len() as u16) else {
            return false;
        };
        let next = (seg, next_ip);
        if i.opcode.conditional() || i.opcode == Opcode::Jmp {
            let Some(target) = direct(&i, next) else {
                return false;
            };
            pending.push(target);
        } else if !i.fallthrough {
            return false;
        }
        if i.fallthrough {
            pending.push(next);
        }
    }
    exits
}

// A linear destination alone loses the new CS of an indirect far transfer.
// Recover it from the same relocated CS-relative pointer used by resolve.
fn indirect_addr(image: &Image, site: &Insn, seg: u16, at: usize) -> Option<Address> {
    if matches!(site.opcode, Opcode::Lcall | Opcode::Ljmp) {
        let [Op::Mem { disp, .. }] = site.ops.as_slice() else {
            return None;
        };
        let r = linear((seg, *disp as u16)) + 2;
        if !image.relocs.contains(&r) {
            return None;
        }
        let [a, b, c, d] = *image.code.get(r - 2..r + 2)? else {
            return None;
        };
        let addr = (u16::from_le_bytes([c, d]), u16::from_le_bytes([a, b]));
        return (linear(addr) == at).then_some(addr);
    }
    in_segment(seg, at)
}

// Even if the caller is itself behind a dispatch table, a relocated far
// transfer records the callee's exact entry and segment in the load module.
fn entries(image: &Image, rejected: &BTreeSet<usize>) -> BTreeSet<Address> {
    let mut roots = BTreeSet::from([(image.cs, image.ip)]);
    for &r in &image.relocs {
        if r < 3 || r >= image.code.len() || rejected.contains(&r) {
            continue;
        }
        if let Some([0x9a | 0xea, a, b, c, d]) = image.code.get(r - 3..r + 2) {
            let addr = (u16::from_le_bytes([*c, *d]), u16::from_le_bytes([*a, *b]));
            if linear(addr) < image.code.len() {
                roots.insert(addr);
            }
        }
    }
    roots
}

// The far-transfer opcode can also be data in the preceding instruction,
// as in PUSH [4FEAh]; PUSH segment. Reject it if reached code instead uses
// the relocated word in an instruction that starts after that byte.
fn false_entries<'a>(image: &'a Image, code: &'a Code) -> impl Iterator<Item = usize> + 'a {
    image.relocs.iter().copied().filter(move |&r| {
        r >= 3
            && matches!(image.code.get(r - 3), Some(0x9a | 0xea))
            && !code.contains_key(&(r - 3))
            && code
                .range(r - 2..r)
                .any(|(&at, i)| at + i.bytes.len() >= r + 2)
    })
}

// A far entry is also false if its direct edges reach undecodable bytes.
// A genuine transfer to them is still reported once its own site is reached.
fn undecodable_entries(image: &Image, code: &Code) -> Vec<usize> {
    let mut incoming = BTreeMap::<usize, Vec<usize>>::new();
    for (&at, i) in code {
        for &target in &i.targets {
            incoming.entry(target).or_default().push(at);
        }
        if i.fallthrough {
            incoming.entry(at + i.bytes.len()).or_default().push(at);
        }
    }
    let far = |r: usize| match image.code.get(r.checked_sub(3)?..r + 2)? {
        &[0x9a | 0xea, a, b, c, d] => Some(linear((
            u16::from_le_bytes([c, d]),
            u16::from_le_bytes([a, b]),
        ))),
        _ => None,
    };
    let sites: Vec<_> = image
        .relocs
        .iter()
        .filter_map(|&r| Some((r, far(r)?)))
        .collect();
    let mut pending: Vec<_> = incoming.keys().copied().collect();
    pending.extend(sites.iter().map(|&(_, at)| at));
    pending.retain(|at| !code.contains_key(at));
    let mut invalid = BTreeSet::new();
    while let Some(at) = pending.pop() {
        if invalid.insert(at) {
            pending.extend(incoming.get(&at).into_iter().flatten());
        }
    }
    sites
        .into_iter()
        .filter(|(_, at)| invalid.contains(at))
        .map(|(r, _)| r)
        .collect()
}

pub fn discover(image: &Image) -> Result<Plan, String> {
    walk(image, false, crate::indirect::resolve)
}

pub(crate) fn check_link_call(
    exe: &crate::mz::Executable,
    relocs: &BTreeSet<usize>,
    at: usize,
    (number, ip): (u8, u16),
) -> Result<(), String> {
    if relocs.range(at.saturating_sub(1)..at + 5).next().is_some() {
        return Err(format!("relocated LINK overlay call at {at:#x}"));
    }
    let overlay = exe
        .overlays
        .get(&number)
        .ok_or_else(|| format!("INT 3Fh at {at:#x} references missing LINK overlay {number}"))?;
    if usize::from(ip) >= overlay.code.len() {
        return Err(format!(
            "INT 3Fh at {at:#x}: offset {ip:#x} outside LINK overlay {number}"
        ));
    }
    Ok(())
}

pub(crate) fn executable(exe: &crate::mz::Executable) -> Result<Plan, String> {
    if exe.overlays.is_empty() {
        return discover(&exe.image);
    }
    crate::overlays::discover(exe)
}

pub(crate) fn overlay(image: &Image, frame: u16, roots: &BTreeSet<u16>) -> Result<Plan, String> {
    let entries = roots.iter().map(|&ip| (0, ip)).collect();
    let (plan, error) = walk_from(image, true, Some(frame), crate::indirect::resolve, entries)?;
    if !plan.mouse.is_empty() {
        return Err("mouse callback in a replaceable overlay".into());
    }
    error.map_or(Ok(plan), Err)
}

pub(crate) fn driver(image: &Image, entries: BTreeSet<Address>) -> Result<Plan, String> {
    let (plan, error) = walk_from(image, false, None, crate::drivers::resolve, entries)?;
    if !plan.mouse.is_empty() {
        return Err("mouse callback in a relocatable driver".into());
    }
    error.map_or(Ok(plan), Err)
}

// _exit(status) calls doexit(status,0,1). Its no-return path passes the
// status to the DOS termination stub. Check both relative calls before
// suppressing the continuation, which can contain the saved DGROUP.
fn borland_exit(d: &[u8], entry: usize) -> bool {
    let Some(wrapper) = d.get(entry..entry + 18) else {
        return false;
    };
    if !wrapper.starts_with(&[
        0x55, 0x8b, 0xec, 0xb8, 1, 0, 0x50, 0x33, 0xc0, 0x50, 0xff, 0x76, 6, 0xe8,
    ]) || !wrapper.ends_with(&[0x5d, 0xcb])
    {
        return false;
    }
    let Some(cleanup) =
        (entry + 16).checked_add_signed(i16::from_le_bytes([wrapper[14], wrapper[15]]) as isize)
    else {
        return false;
    };
    let Some(body) = d.get(cleanup..entry) else {
        return false;
    };
    if !body.starts_with(&[0x55, 0x8b, 0xec, 0x56, 0x8b, 0x76, 8]) {
        return false;
    }
    body.windows(8).enumerate().any(|(i, bytes)| {
        let [0xff, 0x76, 4, 0x90, 0x0e, 0xe8, l, h] = bytes else {
            return false;
        };
        (cleanup + i + 8)
            .checked_add_signed(i16::from_le_bytes([*l, *h]) as isize)
            .and_then(|p| d.get(p..))
            .is_some_and(|s| s.starts_with(&[0x8b, 0xec, 0xb4, 0x4c, 0x8a, 0x46, 4, 0xcd, 0x21]))
    })
}

// Borland C++ 2 startup. A failed start pushes status 3 and calls the common
// exit path, which restores the vectors and ends the process. The saved
// DGROUP and other data follow the call.
fn borland_abort(image: &Image, at: usize, entry: usize) -> bool {
    let d = &image.code;
    let prior = d[..at].strip_suffix(&[0x0e]).unwrap_or(&d[..at]);
    crate::indirect::borland_dgroup(image).is_some()
        && prior.ends_with(&[0xb8, 3, 0, 0x50])
        && entry < at
        && at - entry < 0x200
        && d[entry..].starts_with(&[0x2e, 0x8e, 0x1e, d[6], d[7]])
        && d[entry..at.min(entry + 64)]
            .windows(9)
            .any(|s| matches!(s, [0x8b, 0xec, 0xb4, 0x4c, 0x8a, 0x46, 2 | 4, 0xcd, 0x21]))
}

fn walk(
    image: &Image,
    link: bool,
    resolve: impl Fn(&Image, &Code, &BTreeSet<Address>) -> Targets,
) -> Result<Plan, String> {
    walk_with_roots(image, link, resolve, &BTreeSet::new())
}

pub(crate) fn walk_with_roots(
    image: &Image,
    link: bool,
    resolve: impl Fn(&Image, &Code, &BTreeSet<Address>) -> Targets,
    extra: &BTreeSet<Address>,
) -> Result<Plan, String> {
    let mut rejected = BTreeSet::new();
    loop {
        let mut roots = entries(image, &rejected);
        roots.extend(extra);
        let (plan, error) = walk_from(image, link, None, &resolve, roots)?;
        let count = rejected.len();
        rejected.extend(false_entries(image, &plan.code));
        if error.is_some() {
            rejected.extend(undecodable_entries(image, &plan.code));
        }
        if rejected.len() == count {
            return error.map_or(Ok(plan), Err);
        }
    }
}

// Continue past undecodable paths: they can come from a false entry, which
// only the rest of the graph can disprove. Return the first such error.
fn walk_from(
    image: &Image,
    link: bool,
    frame: Option<u16>,
    resolve: impl Fn(&Image, &Code, &BTreeSet<Address>) -> Targets,
    entries: BTreeSet<Address>,
) -> Result<(Plan, Option<String>), String> {
    let mut error = None;
    let decoder = Decoder::new(link)?;
    let table = if link && frame.is_none() {
        crate::drivers::table(image)?
    } else {
        None
    };
    let mut plan = Plan::default();
    let mut pending: Vec<_> = entries.into_iter().collect();
    plan.roots.extend(pending.iter().copied().map(linear));
    let mut visited = BTreeSet::new();
    let mut segments = BTreeSet::new();
    let mut chains = BTreeMap::new();
    let crt = if !link {
        crate::msc::dgroup(image)
    } else {
        None
    };
    loop {
        while let Some(addr @ (seg, ip)) = pending.pop() {
            if !visited.insert(addr) {
                continue;
            }
            segments.insert(seg);
            let at = linear(addr);
            if at >= image.code.len() {
                error.get_or_insert(format!("target {seg:04x}:{ip:04x} outside load module"));
                continue;
            }
            let i = match plan.code.entry(at) {
                std::collections::btree_map::Entry::Occupied(e) => e.into_mut(),
                std::collections::btree_map::Entry::Vacant(e) => {
                    let Some(mut i) = decoder.decode(&image.code, at) else {
                        if link && image.code[at..].starts_with(&[0xcd, 0x3f]) {
                            error.get_or_insert(format!("truncated LINK overlay call at {at:#x}"));
                            continue;
                        }
                        error.get_or_insert(format!(
                            "invalid instruction at {seg:04x}:{ip:04x} ({at:x})"
                        ));
                        continue;
                    };
                    if i.bytes == [0xea, 0, 0, 0, 0] {
                        if let Some(installer) = vectors::chain(image, seg, ip) {
                            chains.insert(at, (usize::from(seg), installer));
                            i.ops = vec![Op::Mem {
                                seg: Reg::CS,
                                base: Reg::Absent,
                                index: Reg::Absent,
                                disp: i64::from(ip) + 1,
                                width: 4,
                            }];
                        }
                    }
                    e.insert(i)
                }
            };
            if let Some(table) = table {
                crate::drivers::decode(table, i, seg)?;
            }
            if let Some(ds) = crt.filter(|_| seg == image.cs) {
                if let Some(offsets) = crate::msc::crt::startup(
                    &image.code,
                    &image.relocs,
                    &decoder,
                    image.code.get(ds..).unwrap_or_default(),
                    seg,
                    i,
                    &mut plan.guarded,
                ) {
                    for off in offsets {
                        let dest = linear((seg, off));
                        plan.indirect.entry(at).or_default().insert(dest);
                        plan.roots.insert(dest);
                        pending.push((seg, off));
                    }
                }
            }
            if i.ops
                .iter()
                .any(|op| matches!(op, Op::Mem { seg: Reg::CS, .. }))
            {
                plan.cs_at.entry(at).or_default().insert(usize::from(seg));
            }
            let overlay_call = link && link_call(i).is_some();
            if overlay_call && ip.checked_add(5).is_none() {
                error.get_or_insert(format!(
                    "unsupported LINK overlay call wrapping IP at {at:#x}"
                ));
                continue;
            }
            let next = (seg, ip.wrapping_add(i.bytes.len() as u16));
            // Overlay discovery uses local offsets. Far edges leaving this
            // frame become resident roots in the enclosing fixed point.
            let target = direct(i, next)
                .filter(|_| plan.guarded.get(&at) != Some(&false))
                .and_then(|target| match frame {
                    Some(frame) if matches!(i.opcode, Opcode::Lcall | Opcode::Ljmp) => {
                        (target.0 == frame).then_some((0, target.1))
                    }
                    _ => Some(target),
                });
            if let Some(target) = target {
                if let Some((vector, handler)) = vectors::installs(&decoder, image, i, seg, target)
                {
                    plan.irq |= vectors::irq(vector);
                    plan.roots.insert(linear(handler));
                    pending.push(handler);
                }
                if i.opcode == Opcode::Call {
                    let callee = image.code.get(linear(target)..).unwrap_or_default();
                    let prior = &image.code[..at];
                    let handler = match prior {
                        // IRQ installer takes ES:DI and AL. Drivers can pass
                        // a configured IRQ in AL and use BX to copy CS to ES.
                        [.., 0xbf, a, b, 0x8c, 0xc8, 0x8e, 0xc0, 0xb0, _]
                        | [.., 0xbf, a, b, 0x8c, 0xcb, 0x8e, 0xc3]
                            if callee.starts_with(&[0x50, 0x3c, 8, 0x73, 7, 4, 8, 0xe8]) =>
                        {
                            Some((seg, u16::from_le_bytes([*a, *b])))
                        }
                        [.., 0xbf, a, b, 0x8c, 0xc8, 0x8e, 0xc0, 0xb0, _]
                            if callee.starts_with(&[
                                0x50, 0x57, 6, 6, 0x57, 0x32, 0xe4, 0xd1, 0xe0, 0xd1, 0xe0, 0x8b,
                                0xf8, 0x33, 0xc0, 0x8e, 0xc0, 0x58, 0xab, 0x58, 0xab,
                            ]) =>
                        {
                            Some((seg, u16::from_le_bytes([*a, *b])))
                        }
                        [.., 0x6a, _, 0x68, c, e, 0x68, a, b, 0x0e]
                        | [.., 0xb0, _, 0x50, 0xb8, c, e, 0x50, 0xb8, a, b, 0x50, 0x0e]
                            if callee.starts_with(&[
                                0x55, 0x8b, 0xec, 0x1e, 0x8a, 0x46, 10, 0xc5, 0x56, 6, 0xb4, 0x25,
                                0xcd, 0x21,
                            ]) =>
                        {
                            Some((u16::from_le_bytes([*c, *e]), u16::from_le_bytes([*a, *b])))
                        }
                        _ => None,
                    };
                    if let Some(handler) = handler {
                        plan.irq = true;
                        plan.roots.insert(linear(handler));
                        pending.push(handler);
                    }
                }
                if i.opcode == Opcode::Call
                    && (image.code[..at].ends_with(&[0x0e])
                        && borland_exit(&image.code, linear(target))
                        || borland_abort(image, at, linear(target)))
                {
                    i.fallthrough = false;
                }
                if i.opcode == Opcode::Lcall
                    && image.relocs.contains(&(at + i.bytes.len() - 2))
                    && pascal_exit(&decoder.cs, image, target)
                {
                    i.fallthrough = false;
                }
                if !i.targets.contains(&linear(target)) {
                    i.targets.push(linear(target));
                }
                pending.push(target);
            }
            if i.fallthrough {
                if i.opcode.is_call() || overlay_call {
                    plan.roots.insert(linear(next));
                }
                pending.push(next);
            }
            if i.bytes == [0xcd, 0x33] {
                if let Some(handler) = vectors::mouse(&decoder, image, seg, at) {
                    plan.irq = true;
                    plan.mouse.insert(handler);
                    plan.roots.insert(linear(handler));
                    pending.push(handler);
                }
            }
            // DOS set-vector: mov dx,handler; push cs; pop ds; mov ax,25xxh; int 21h.
            // Borland loads AX first.
            if i.bytes == [0xcd, 0x21] {
                if let Some((vector, handler)) = vectors::installed(image, seg, at) {
                    plan.irq |= vectors::irq(vector);
                    plan.roots.insert(linear(handler));
                    pending.push(handler);
                }
                if let [.., 0xba, a, b, 0x0e, 0x1f, 0xb8, vector, 0x25]
                | [.., 0x0e, 0x1f, 0xba, a, b, 0xb8, vector, 0x25]
                | [.., 0xb8, vector, 0x25, 0x0e, 0x1f, 0xba, a, b]
                | [.., 0xb8, vector, 0x25, 0x8c, 0xca, 0x8e, 0xda, 0xba, a, b] =
                    &image.code[..at]
                {
                    plan.irq |= vectors::irq(*vector);
                    let handler = (seg, u16::from_le_bytes([*a, *b]));
                    plan.roots.insert(linear(handler));
                    pending.push(handler);
                }
            }
        }
        // New code can add tables and stores that feed previously seen
        // indirect sites. Revisit all candidates, including fresh CS aliases.
        for (site, targets) in resolve(image, &plan.code, &visited) {
            plan.indirect.entry(site).or_default().extend(targets);
        }
        let mut callbacks = crate::indirect::far_callbacks(image, &plan.code, &visited);
        if let Some(ds) = crate::msc::dgroup(image) {
            crate::msc::callbacks(image, ds, &plan.code, &visited, &mut callbacks);
        }
        for (&site, targets) in &callbacks {
            for &addr in targets {
                plan.indirect.entry(site).or_default().insert(linear(addr));
                plan.roots.insert(linear(addr));
                if !visited.contains(&addr) {
                    pending.push(addr);
                }
            }
        }
        for (&site, targets) in &plan.indirect {
            if callbacks.contains_key(&site) {
                continue;
            }
            for &at in targets {
                plan.roots.insert(at);
                let mut local = false;
                for &seg in &segments {
                    if in_segment(seg, site).is_some_and(|p| visited.contains(&p)) {
                        if let Some(addr) = indirect_addr(image, &plan.code[&site], seg, at) {
                            local = true;
                            if !visited.contains(&addr) {
                                pending.push(addr);
                            }
                        }
                    }
                }
                if !local && !plan.code.contains_key(&at) {
                    let addr = segments
                        .iter()
                        .rev()
                        .find_map(|&seg| in_segment(seg, at))
                        .ok_or_else(|| format!("unknown segment for {site:x} -> {at:x}"))?;
                    pending.push(addr);
                }
            }
        }
        if !pending.is_empty() {
            continue;
        }
        // Only now is a call without destinations known to need them. Attach
        // the last set alone: earlier ones can include operands of code that
        // was not decoded yet.
        let assumed =
            crate::pointers::candidates(&decoder, image, &plan.code, &visited, &plan.indirect);
        for &addr in assumed.values().flatten() {
            plan.roots.insert(linear(addr));
            if !visited.contains(&addr) {
                pending.push(addr);
            }
        }
        if pending.is_empty() {
            for (site, targets) in assumed {
                let targets = targets.into_iter().map(linear);
                plan.indirect.entry(site).or_default().extend(targets);
            }
            plan.x87 = plan.code.values().any(crate::fpu::required);
            for (at, (cs, installer)) in chains {
                if ![0, 2, 4, 6, 11, 16, 18, 20, 25]
                    .iter()
                    .all(|n| plan.code.contains_key(&(installer + n)))
                {
                    return Err(format!("unreachable vector installer at {installer:#x}"));
                }
                for site in [installer + 6, installer + 11, at] {
                    if plan.cs_at.get(&site) != Some(&BTreeSet::from([cs])) {
                        return Err(format!("saved vector at {site:#x} reached with a CS alias"));
                    }
                    let i = plan
                        .code
                        .get(&site)
                        .ok_or("missing saved vector instruction")?;
                    let body = crate::lower::lower(&crate::reloc::patch(image, i)?)
                        .ok_or("invalid saved vector instruction")?;
                    plan.seams.insert(site, body);
                }
            }
            // Polling also paces and presents frames.
            plan.irq |= crate::vga::hooks_memory(&plan.code);
            // It also continues sounds started through the built-in driver.
            plan.irq |= image.code.windows(12).any(|s| s == b"CT-VOICE.DRV");
            return Ok((plan, error));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn image(bytes: &[u8]) -> Image {
        Image {
            code: bytes.to_vec(),
            cs: 0,
            ip: 0,
            relocs: Default::default(),
        }
    }

    fn direct_only(img: &Image) -> Plan {
        walk(img, false, |_, _, _| Targets::new()).unwrap()
    }

    #[test]
    fn typed_prefixes_keep_word_dword_and_repeat_forms_distinct() {
        use crate::{Reg, Repeat, Size};
        let img = image(&[
            0x98, 0x66, 0x98, 0x99, 0x66, 0x99, 0x66, 0x8b, 0xca, 0xf3, 0x2e, 0xa5, 0xf3, 0xa7,
            0xf2, 0xae, 0x67, 0xa5, 0xc3,
        ]);
        let p = direct_only(&img);
        let code = &p.code;
        assert_eq!(code[&0].opcode, Opcode::Cbw);
        assert_eq!(code[&1].opcode, Opcode::Cwde);
        assert_eq!(code[&3].opcode, Opcode::Cwd);
        assert_eq!(code[&4].opcode, Opcode::Cdq);
        assert_eq!(code[&6].prefixes.operand, Size::Dword);
        assert_eq!(code[&6].ops, [Op::Reg(Reg::ECX), Op::Reg(Reg::EDX)]);
        assert_eq!(code[&9].prefixes.segment, Reg::CS);
        assert_eq!(code[&9].prefixes.repeat, Repeat::Rep);
        assert_eq!(code[&12].prefixes.repeat, Repeat::Repe);
        assert_eq!(code[&14].prefixes.repeat, Repeat::Repne);
        assert_eq!(code[&16].prefixes.address, Size::Dword);
        assert!(crate::lower::lower(&code[&16]).is_none());
        assert!(crate::lower::lower(&code[&9])
            .unwrap()
            .contains("str_movsw(CS, 1)"));
    }

    #[test]
    fn skips_inline_data_but_continues_after_unlowered_ops() {
        let img = image(&[
            0x66, 0x90, 0xd9, 0x2e, 0x10, 0, 0x0f, 0x85, 2, 0, 0xeb, 1, 0xc3, 0xc3,
        ]);
        let p = direct_only(&img);
        assert_eq!(
            p.code.keys().copied().collect::<Vec<_>>(),
            [0, 2, 6, 10, 12, 13]
        );
        assert_eq!(p.code[&2].opcode, Opcode::Fldcw);
        assert_eq!(p.code[&6].targets, [12]);
        assert_eq!(p.code[&10].targets, [13]);
    }

    #[test]
    fn link_calls_skip_inline_arguments_only_in_overlay_programs() {
        // The MOV immediate and the bytes after RET are not call sites.
        let img = image(&[
            0xb8, 0xcd, 0x3f, 0xcd, 0x3f, 0x90, 0x90, 0x90, 0xc3, 0xcd, 0x3f,
        ]);
        assert_eq!(direct_only(&img).code[&3].bytes.len(), 2);
        let plan = walk(&img, true, |_, _, _| Targets::new()).unwrap();
        assert_eq!(link_call(&plan.code[&3]), Some((0x90, 0x9090)));
        assert_eq!(plan.code.keys().copied().collect::<Vec<_>>(), [0, 3, 8]);
        assert_eq!(plan.roots, BTreeSet::from([0, 8]));
        let short = image(&[0xcd, 0x3f, 1, 0]);
        assert!(walk(&short, true, |_, _, _| Targets::new())
            .unwrap_err()
            .contains("truncated LINK overlay call"));
        let mut wrapped = image(&[]);
        wrapped.ip = 0xfffc;
        wrapped.code.resize(0xfffc, 0xc3);
        wrapped.code.extend([0xcd, 0x3f, 1, 0, 0]);
        assert!(walk(&wrapped, true, |_, _, _| Targets::new())
            .unwrap_err()
            .contains("wrapping IP"));
    }

    #[test]
    fn emulator_interrupts_decode_as_x87() {
        let img = image(&[
            0xcd, 0x39, 0x5e, 0xf8, // FSTP qword [bp-8]
            0xcd, 0x3c, 0xdd, 0x1f, // FSTP qword es:[bx]
            0xcd, 0x3c, 0x1d, 0x06, 0x34, 0x12, // FLD qword ds:[1234h]
            0xcd, 0x3e, 0xf2, 0x90, 0xcd, 0x3d, 0xc3,
        ]);
        let p = direct_only(&img);
        assert_eq!(
            p.code.keys().copied().collect::<Vec<_>>(),
            [0, 4, 8, 14, 18, 20]
        );
        let mem = |at: usize| match p.code[&at].ops[..] {
            [Op::Mem { seg, width, .. }] => (seg, width),
            _ => panic!(),
        };
        assert_eq!(mem(0), (Reg::SS, 8));
        assert_eq!(mem(4), (Reg::ES, 8));
        assert_eq!(mem(8), (Reg::DS, 8));
        assert_eq!(p.code[&14].opcode, Opcode::Fshortcut);
        assert_eq!(p.code[&18].opcode, Opcode::Wait);
    }

    #[test]
    fn rejects_far_opcode_inside_previous_operand() {
        // PUSH [4FEAh]; PUSH 1 (relocated); RET. EA 4F 68 01 00 is no jump.
        let mut img = image(&[0xff, 0x36, 0xea, 0x4f, 0x68, 1, 0, 0xc3]);
        img.relocs.insert(5);
        img.code.resize(0x7000, 0xff);
        // Reached or not, the operand must not contribute an entry.
        let mut unreached = img.clone();
        unreached.code.insert(0, 0xc3);
        unreached.relocs = BTreeSet::from([6]);
        assert_eq!(direct_only(&unreached).roots, BTreeSet::from([0]));
        let p = direct_only(&img);
        assert_eq!(p.roots, BTreeSet::from([0]));
        assert_eq!(p.code.keys().copied().collect::<Vec<_>>(), [0, 4, 7]);
    }

    #[test]
    fn pascal_exit_does_not_decode_trailing_data() {
        let mut img = image(&[
            0x9a, 6, 0, 0, 0, 0x6e, // far call; inline data
            0x33, 0xc9, 0x33, 0xdb, 0xba, 2, 0, 0x8e, 0xda, 0xfb, // clear CX/BX; set DS; STI
            0xa3, 0x32, 0, // save exit code
            0xb4, 0x4c, 0xcd, 0x21,
        ]);
        img.relocs.extend([3, 11]);
        let mut plan = discover(&img).unwrap();
        assert!(!plan.code.contains_key(&5));
        assert!(!plan.roots.contains(&5));
        crate::seam::analyze(&img, &mut plan).unwrap();
        crate::verify::verify(&img, &plan).unwrap();

        // A synthetic far call to ExitProc resumes at the same exit as JE.
        img.code
            .splice(19..19, [0x74, 8, 0xb8, 29, 0, 0x0e, 0x50, 0x06, 0x53, 0xcb]);
        assert!(!discover(&img).unwrap().roots.contains(&5));

        // If the synthetic continuation can return, retain the caller's root.
        img.code[22] = 33;
        img.code.push(0xcb);
        assert!(discover(&img).unwrap().roots.contains(&5));
    }

    #[test]
    fn relocated_alternate_entry_and_call_continuations() {
        let mut img = image(&[0x9a, 0, 0, 1, 0, 0xc3, 0x9a, 5, 0, 1, 0]);
        img.relocs.extend([3, 9]);
        img.code.resize(16, 0);
        img.code.extend([0xe8, 1, 0, 0xcb, 0xc3, 0xcb]);
        let p = direct_only(&img);
        assert_eq!(p.roots, BTreeSet::from([0, 5, 16, 19, 21]));
        assert_eq!(p.code[&0].targets, [16]);
        assert_eq!(p.code[&16].targets, [20]);
        assert!(!p.code.contains_key(&6));
    }

    #[test]
    fn aliased_jump_can_wrap_only_one_ip() {
        // 0:0010 and 1:0000 share the same instruction bytes.
        let mut img = image(&[0x9a, 0, 0, 1, 0, 0xeb, 9]);
        img.code.resize(16, 0xc3);
        img.code.extend([0xeb, 0xfb]);
        img.code.resize(16 + 65536, 0xc3);
        let p = direct_only(&img);
        let targets: BTreeSet<_> = p.code[&16].targets.iter().copied().collect();
        assert_eq!(targets, BTreeSet::from([13, 65549]));
        assert!(targets.iter().all(|t| p.code.contains_key(t)));
    }

    #[test]
    fn indirect_fixed_point_revisits_old_sites() {
        let img = image(&[0xff, 0xd0, 0xc3, 0, 0xff, 0xe3, 0, 0xc3, 0xc3]);
        let p = walk(&img, false, |_, code, _| {
            let mut candidates = Targets::from([(0, BTreeSet::from([4]))]);
            if code.contains_key(&4) {
                candidates.insert(4, BTreeSet::from([7]));
            }
            if code.contains_key(&7) {
                candidates.get_mut(&0).unwrap().insert(8);
            }
            candidates
        })
        .unwrap();
        assert_eq!(p.roots, BTreeSet::from([0, 2, 4, 7, 8]));
        assert_eq!(p.indirect[&0], BTreeSet::from([4, 8]));
        assert_eq!(p.code.len(), 5);
        assert!(p.code[&0].targets.is_empty());
    }

    #[test]
    fn indirect_far_pointer_changes_segment_before_wrapping_jump() {
        let mut img = image(&[0x2e, 0xff, 0x1e, 6, 0, 0xc3, 0, 0, 1, 0]);
        img.relocs.insert(8);
        img.code.resize(16, 0xc3);
        img.code.extend([0xeb, 0xfb]);
        img.code.resize(16 + 65536, 0xcb);
        let p = walk(&img, false, |_, _, _| {
            Targets::from([(0, BTreeSet::from([16]))])
        })
        .unwrap();
        assert_eq!(p.code[&16].targets, [65549]);
        assert!(p.roots.contains(&5));
    }

    #[test]
    fn discovers_installed_interrupt_handler_and_stops_at_exit() {
        let img = image(&[
            0xba, 15, 0, 0x0e, 0x1f, 0xb8, 0x23, 0x25, 0xcd, 0x21, 0xb4, 0x4c, 0xcd, 0x21, 0xff,
            0xcf,
        ]);
        let p = direct_only(&img);
        assert!(p.roots.contains(&15));
        assert!(!p.irq);
        assert_eq!(p.code[&15].opcode, Opcode::Iret);
        assert!(!p.code.contains_key(&14));
        let mut irq = img;
        irq.code[6] = 15;
        assert!(direct_only(&irq).irq);
    }
}
