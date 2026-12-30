//! Locate host-service boundaries on the decoded graph. The AH slice and
//! enclosing call targets are evidence for rewiring, never permission to
//! skip guest setup, retry branches, flag tests or register restoration.
use crate::{Image, Insn, Op, Opcode, Plan, Reg};
use std::collections::{BTreeMap, BTreeSet};

#[derive(Debug, Default, PartialEq, Eq)]
pub struct Slice {
    pub values: BTreeSet<u16>,
    pub definitions: BTreeSet<usize>,
    /// At least one path reaches an input, call, or unmodelled definition.
    pub unknown: bool,
}

#[derive(Debug, PartialEq, Eq)]
pub enum Service {
    Interrupt { vector: u8, ah: Slice },
    Link { number: u8, ip: u16 },
    BiosTicks,
    CrtPoll,
}

#[derive(Debug, PartialEq, Eq)]
pub struct Site {
    pub at: usize,
    /// Exclusive end of the instruction replaced by the host call.
    pub resume: usize,
    /// Nearest incoming call targets or image entry, including shared tails.
    pub entries: BTreeSet<usize>,
    pub service: Service,
}

struct Graph<'a> {
    plan: &'a Plan,
    pred: BTreeMap<usize, Vec<usize>>,
    entries: BTreeSet<usize>,
}

impl<'a> Graph<'a> {
    fn new(image: &Image, plan: &'a Plan) -> Self {
        let mut entries = BTreeSet::from([image.cs as usize * 16 + image.ip as usize]);
        let mut pred = BTreeMap::<_, Vec<_>>::new();
        for i in plan.code.values() {
            if i.fallthrough {
                pred.entry(i.at + i.bytes.len()).or_default().push(i.at);
            }
            let extra = plan.indirect.get(&i.at).into_iter().flatten();
            let targets = i.targets.iter().chain(extra);
            match i.opcode {
                Opcode::Int if crate::discover::link_call(i).is_some() => entries.extend(targets),
                Opcode::Call | Opcode::Lcall => entries.extend(targets),
                Opcode::Ret | Opcode::Retf | Opcode::Iret => {}
                _ => {
                    for &target in targets {
                        pred.entry(target).or_default().push(i.at);
                    }
                }
            }
        }
        Self {
            plan,
            pred,
            entries,
        }
    }

    fn wrappers(&self, site: usize) -> BTreeSet<usize> {
        let mut seen = BTreeSet::new();
        let mut pending = vec![site];
        let mut wrappers = BTreeSet::new();
        while let Some(at) = pending.pop() {
            if !seen.insert(at) {
                continue;
            }
            if self.entries.contains(&at) {
                wrappers.insert(at);
            } else if let Some(pred) = self.pred.get(&at) {
                pending.extend(pred);
            }
        }
        wrappers
    }

    fn slice(&self, image: &Image, site: usize, input: Lane) -> Slice {
        let mut slice = Slice::default();
        let mut retry = false;
        let mut seen = BTreeSet::new();
        let mut pending = vec![(site, input)];
        while let Some((at, lane)) = pending.pop() {
            if !seen.insert((at, lane)) {
                continue;
            }
            if self.entries.contains(&at) || self.plan.roots.contains(&at) {
                slice.unknown = true;
            }
            let Some(pred) = self.pred.get(&at) else {
                slice.unknown = true;
                continue;
            };
            for &p in pred {
                let i = &self.plan.code[&p];
                if lane == register(Reg::BH)
                    && input == register(Reg::AH)
                    && self.retry_edge(image, site, at, i)
                {
                    retry = true;
                    continue;
                }
                match source(i, lane) {
                    Source::From(next) => pending.push((p, next)),
                    Source::Constant(n) if !relocated(image, i) => {
                        slice.values.insert(n);
                        slice.definitions.insert(p);
                    }
                    _ => slice.unknown = true,
                }
            }
        }
        // Induction over retry count: only the native create/open services
        // (src/runtime/common/files.c) are assumed here to return with BX unchanged.
        // The helper restores BX, so a retry adds no new AH values.
        slice.unknown |= slice.values.is_empty()
            || (retry && !slice.values.iter().all(|v| matches!(v, 0x3c | 0x3d)));
        slice
    }

    // Validate the full back edge. A call continuation is a discovery root,
    // so do not simply propagate registers across arbitrary root addresses.
    fn retry_edge(&self, image: &Image, site: usize, copy: usize, branch: &Insn) -> bool {
        let code = &self.plan.code;
        if branch.opcode != Opcode::Jb || branch.targets != [copy] || relocated(image, branch)
            || code[&copy].bytes != [0x8b, 0xc3] // MOV AX,BX
            || code[&site].bytes != [0xcd, 0x21]
            || self.pred[&site] != [copy]
        {
            return false;
        }
        let mut at = branch.at;
        let mut helper = false;
        let mut seen = BTreeSet::new();
        while at != site {
            if !seen.insert(at) || self.entries.contains(&at) {
                return false;
            }
            let Some([p]) = self.pred.get(&at).map(Vec::as_slice) else {
                return false;
            };
            let i = &code[p];
            if relocated(image, i) || self.plan.indirect.contains_key(p) {
                return false;
            }
            if i.opcode == Opcode::Call {
                let [target] = i.targets.as_slice() else {
                    return false;
                };
                if helper || i.bytes.first() != Some(&0xe8) || !self.saves_bx(image, *target) {
                    return false;
                }
                helper = true;
            } else if self.plan.roots.contains(&at)
                || (*p != site
                    && !matches!(
                        i.opcode,
                        Opcode::Cld | Opcode::Jb | Opcode::Cmp | Opcode::Jne
                    ))
            {
                return false;
            }
            at = *p;
        }
        helper
    }

    // Require a register-save prefix ending in PUSH BX and its inverse
    // on every return. Between them only accept stack-neutral operations
    // and direct, independently checked leaf calls. As in the compiler ABI,
    // the DS file-list field exchanged with BX is disjoint from saved words.
    fn saves_bx(&self, image: &Image, mut at: usize) -> bool {
        let mut pops = Vec::new();
        while let Some(i) = self.plan.code.get(&at) {
            let [op @ (0x50..=0x53 | 0x55..=0x57)] = i.bytes.as_slice() else {
                break;
            };
            if relocated(image, i) {
                return false;
            }
            pops.push(op + 8);
            at += 1;
            if *op == 0x53 {
                pops.reverse();
                return self.balanced(image, at, &pops);
            }
        }
        false
    }

    fn balanced(&self, image: &Image, start: usize, pops: &[u8]) -> bool {
        let mut pending = vec![start];
        let mut seen = BTreeSet::new();
        let mut returned = false;
        while let Some(at) = pending.pop() {
            if !seen.insert(at) {
                continue;
            }
            let Some(i) = self.plan.code.get(&at) else {
                return false;
            };
            if relocated(image, i) || self.plan.indirect.contains_key(&at) {
                return false;
            }
            let next = at + i.bytes.len();
            match i.opcode {
                Opcode::Pop | Opcode::Ret => {
                    for (n, &op) in pops.iter().chain([0xc3].iter()).enumerate() {
                        let Some(j) = self.plan.code.get(&(at + n)) else {
                            return false;
                        };
                        if j.bytes != [op] || relocated(image, j) {
                            return false;
                        }
                    }
                    returned = true;
                    continue;
                }
                Opcode::Call if !pops.is_empty() && i.bytes.first() == Some(&0xe8) => {
                    let [target] = i.targets.as_slice() else {
                        return false;
                    };
                    if !self.balanced(image, *target, &[]) {
                        return false;
                    }
                }
                Opcode::Je | Opcode::Jne | Opcode::Jmp => {
                    let [target] = i.targets.as_slice() else {
                        return false;
                    };
                    pending.push(*target);
                }
                Opcode::Cmp | Opcode::Cld | Opcode::Stc => {}
                Opcode::Mov | Opcode::Lea | Opcode::Xor | Opcode::Or
                    if matches!(i.ops.first(),
                    Some(Op::Reg(r)) if matches!(*r, Reg::BL | Reg::BH | Reg::BX | Reg::DI | Reg::AH)) =>
                    {}
                Opcode::Xchg
                    if !pops.is_empty()
                        && matches!(i.ops.as_slice(),
                    [Op::Mem { seg, base, index, width: 2, .. }, Op::Reg(r)]
                        if *seg == Reg::DS && *base == Reg::DI && *index == Reg::Absent && *r == Reg::BX) =>
                    {}
                Opcode::Int
                    if pops.is_empty()
                        && i.bytes == [0xcd, 0x21]
                        && at == start + 2
                        && self.pred[&at] == [start]
                        && self.plan.code[&start].bytes == [0xb4, 0x3e] => {}
                _ => return false,
            }
            if i.fallthrough {
                pending.push(next);
            }
        }
        returned
    }
}

fn relocated(image: &Image, i: &Insn) -> bool {
    image
        .relocs
        .range(i.at.saturating_sub(1)..i.at + i.bytes.len())
        .next()
        .is_some()
}

// Keep byte aliases distinct: a write to AL leaves AH intact, whereas a
// write to AX defines both. DS tracking needs a full word for the BDA.
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
struct Lane(Reg, u16);

fn register(name: Reg) -> Lane {
    match name {
        Reg::AH => Lane(Reg::AX, 0xff00),
        Reg::AL => Lane(Reg::AX, 0xff),
        Reg::BH => Lane(Reg::BX, 0xff00),
        Reg::BL => Lane(Reg::BX, 0xff),
        Reg::CH => Lane(Reg::CX, 0xff00),
        Reg::CL => Lane(Reg::CX, 0xff),
        Reg::DH => Lane(Reg::DX, 0xff00),
        Reg::DL => Lane(Reg::DX, 0xff),
        _ => Lane(name, 0xffff),
    }
}

enum Source {
    From(Lane),
    Constant(u16),
    Unknown,
}

fn source(i: &Insn, lane: Lane) -> Source {
    let m = i.opcode;
    match m {
        Opcode::Cmp
        | Opcode::Test
        | Opcode::Cld
        | Opcode::Nop
        | Opcode::Cli
        | Opcode::Sti
        | Opcode::Ljmp => return Source::From(lane),
        _ if m.is_jcc() || m == Opcode::Jmp => return Source::From(lane),
        Opcode::Push | Opcode::Pop if lane.0 == Reg::SP => return Source::Unknown,
        Opcode::Push => return Source::From(lane),
        Opcode::Lds if lane.0 == Reg::DS => return Source::Unknown,
        Opcode::Les if lane.0 == Reg::ES => return Source::Unknown,
        Opcode::Mov
        | Opcode::Lds
        | Opcode::Les
        | Opcode::Pop
        | Opcode::Xor
        | Opcode::Sub
        | Opcode::Add
        | Opcode::Inc
        | Opcode::Dec
        | Opcode::Lea
        | Opcode::And
        | Opcode::Or
        | Opcode::Xchg => {}
        _ => return Source::Unknown,
    }
    let destinations = if m == Opcode::Xchg { 2 } else { 1 };
    for (idx, op) in i.ops.iter().take(destinations).enumerate() {
        let Op::Reg(name) = op else { continue };
        let low = match *name {
            Reg::EAX => Reg::AX,
            Reg::ECX => Reg::CX,
            Reg::EDX => Reg::DX,
            Reg::EBX => Reg::BX,
            name => name,
        };
        let Lane(dst, mask) = register(low);
        if lane.0 != dst || lane.1 & mask == 0 {
            continue;
        }
        if lane.1 & mask != lane.1 || low != *name {
            return Source::Unknown;
        }
        let rhs = i.ops.get(1 - idx);
        if matches!(m, Opcode::Xor | Opcode::Sub) && Some(op) == rhs {
            return Source::Constant(0);
        }
        // Express the wanted bits relative to the written operand, then
        // project them into the source register (e.g. MOV AH, BL).
        let wanted = lane.1 >> mask.trailing_zeros();
        return match (m, rhs) {
            (Opcode::Mov, Some(Op::Imm(n))) => {
                Source::Constant((*n as u16 & wanted) >> wanted.trailing_zeros())
            }
            (Opcode::Mov | Opcode::Xchg, Some(Op::Reg(src))) => {
                let Lane(reg, bits) = register(*src);
                Source::From(Lane(reg, wanted << bits.trailing_zeros()))
            }
            _ => Source::Unknown,
        };
    }
    Source::From(lane)
}

/// Analyze only instruction starts supplied by discovery. In particular,
/// CD xx in a displacement or a compiler output template is not an INT.
pub fn sites(image: &Image, plan: &Plan) -> Result<Vec<Site>, String> {
    let graph = Graph::new(image, plan);
    let mut sites = Vec::new();
    for i in plan.code.values() {
        let service = match (i.opcode, i.ops.as_slice()) {
            (Opcode::Int, _) if crate::discover::link_call(i).is_some() => {
                let (number, ip) = crate::discover::link_call(i).unwrap();
                let link = plan.link.as_ref().ok_or("missing LINK overlay layout")?;
                let target = link.modules.get(&number).ok_or("missing LINK overlay")?;
                if i.targets != [target.start + usize::from(ip)] || relocated(image, i) {
                    return Err(format!("invalid LINK call at {:#x}", i.at));
                }
                Service::Link { number, ip }
            }
            (Opcode::Int | Opcode::Int3, ops) => {
                let vector = match ops {
                    [Op::Imm(n)] => u8::try_from(*n).ok(),
                    [] if i.opcode == Opcode::Int3 => Some(3),
                    _ => None,
                }
                .ok_or_else(|| format!("invalid interrupt at {:x}", i.at))?;
                if relocated(image, i) {
                    return Err(format!("relocated interrupt at {:x}", i.at));
                }
                Service::Interrupt {
                    vector,
                    ah: graph.slice(image, i.at, register(Reg::AH)),
                }
            }
            // Crt waits for a tick edge using BL or BX. The countdown
            // loop uses BL; Delay reuses that loop with DI=0.
            (Opcode::Cmp, _)
                if matches!(
                    image.code.get(i.at..i.at + 5),
                    Some([0x26, 0x3a | 0x3b, 0x1d, 0x74, 0xfb] | [0x26, 0x3a, 0x1d, 0x74, 0xf3])
                ) && !relocated(image, i) =>
            {
                Service::CrtPoll
            }
            (
                Opcode::Mov,
                [Op::Reg(dst), Op::Mem {
                    seg,
                    base,
                    index,
                    disp: 0x6c,
                    width: 2,
                }],
            ) if *dst == Reg::AX
                && *seg == Reg::DS
                && *base == Reg::Absent
                && *index == Reg::Absent
                && !relocated(image, i) =>
            {
                let ds = graph.slice(image, i.at, register(Reg::DS));
                if ds.unknown || ds.values != BTreeSet::from([0x40]) {
                    continue;
                }
                Service::BiosTicks
            }
            _ => continue,
        };
        sites.push(Site {
            at: i.at,
            resume: i.at + i.bytes.len(),
            entries: graph.wrappers(i.at),
            service,
        });
    }
    Ok(sites)
}

pub fn analyze(image: &Image, plan: &mut Plan) -> Result<(), String> {
    let d = &image.code;
    crate::drivers::seams(image, plan)?;
    for (&at, i) in &plan.code {
        // Microsoft int86 builds INT n; RETF on the stack. The caller
        // saves BP itself. INT 25/26 have a different stack convention.
        if crate::msc::int86(image, &plan.code, i) {
            plan.seams.insert(
                at,
                format!(
                    "uint16_t stub = wregs[BP]-10; uint8_t n = GetMemB(SS, stub+1); \
                 if (GetMemW(SS, stub-4) != stub || GetMemW(SS, stub-2) != sregs[SS] || \
                     GetMemB(SS, stub) != 0xcd || GetMemB(SS, stub+2) != 0xcb || \
                     n == 0x25 || n == 0x26) tpc_trap(\"unsupported int86 stub\", {at}); \
                 dos_interrupt(n);"
                ),
            );
        }
        // A PUSHF/far call to the previously saved IRQ0 handler uses IRET.
        // The BIOS vector is synthetic; installed handlers are guest roots.
        if i.bytes == [0xff, 0x1f]
            && matches!(&d[..at], [.., 0x33, 0xc0, 0x2e, 0xa3, _, _, 0xbb, _, _])
            && d[at + 2..].starts_with(&[0x5f, 0x5e, 0x1f, 7, 0x5a, 0x59, 0x5b, 0x58, 0xcf])
        {
            plan.seams.insert(at,"uint16_t off = GetMemW(DS, wregs[BX]), seg = GetMemW(DS, wregs[BX]+2); if (!seg && off == 8) { bios_refresh_ticks(); do_popf(); } else { PushWord(sregs[CS]); PushWord(ip); sregs[CS] = seg; ip = off; }".into());
        }
        // PUSHF before an indirect far call: the callee returns with IRET, so
        // this chains to a saved vector. The dispatcher knows all installed
        // handlers and the synthetic BIOS vectors.
        if i.opcode == Opcode::Lcall
            && matches!(i.ops.as_slice(), [Op::Mem { .. }])
            && plan
                .code
                .get(&(at.wrapping_sub(1)))
                .is_some_and(|p| p.opcode == Opcode::Pushf)
            && !plan.indirect.contains_key(&at)
            && !plan.seams.contains_key(&at)
        {
            let body = crate::lower::lower(&crate::reloc::patch(image, i)?);
            plan.seams.extend(body.map(|body| (at, body)));
        }
        // int86x builds PUSH BP; INT n; POP BP; RETF on the stack. Some
        // versions clear CF before the call or load DGROUP first.
        let head = |entry: usize| {
            at >= entry
                && d[at - entry..]
                    .starts_with(&[0x55, 0x8b, 0xec, 0x83, 0xec, 14, 0x56, 0x57, 0x1e])
        };
        let (entry, body) = match d[..at].last() {
            Some(0xf8) => (93, 84),
            _ if head(92) => (92, 83),
            _ => (98, 83),
        };
        if i.bytes == [0xff, 0x5e, 0xfc]
            && head(entry)
            && (entry != 98 || matches!(d[at - 89..at - 83], [0xb8, _, _, 0x8e, 0xd8, 0x1e]))
            && d[at - body..].starts_with(&[
                0x8d, 0x4e, 0xf2, 0x89, 0x4e, 0xfc, 0x8c, 0x56, 0xfe, 0xc6, 0x46, 0xf2, 0x55, 0xc6,
                0x46, 0xf3, 0xcd, 0x8b, 0x46, 6, 0x88, 0x46, 0xf4, 0xc7, 0x46, 0xf5, 0x5d, 0xcb,
            ])
        {
            let vectors: BTreeSet<_> = plan
                .code
                .values()
                .filter(|j| j.targets.contains(&(at - entry)))
                .map(|j| match &d[..j.at] {
                    [.., 0xb8, n, 0, 0x50] if !matches!(n, 0x25 | 0x26) => Some(*n),
                    _ => None,
                })
                .collect();
            let body = match vectors.into_iter().collect::<Vec<_>>().as_slice() {
                [Some(n)] => format!("dos_interrupt({n});"),
                // The vector is the first argument. The stub saves BP, which
                // some BIOS services change.
                _ => "uint16_t bp = wregs[BP]; dos_interrupt(GetMemB(SS, bp + 6)); wregs[BP] = bp;"
                    .into(),
            };
            plan.seams.insert(at, body);
        }
    }
    // Apply the operands that the startup patches into its table walker. The
    // stores themselves stay, as the image can be read back.
    if let Some((walker, patches)) = crate::indirect::borland_walker(image) {
        if plan.code.contains_key(&walker) {
            for at in patches {
                if let Some(i) = plan.code.get(&at) {
                    let body = crate::lower::lower(&crate::reloc::patch(image, i)?);
                    plan.seams.extend(body.map(|body| (at, body)));
                }
            }
            plan.seams.insert(
                walker,
                format!("SetModRMRegB(32, GetMemB(CS, 0x{:x}));", walker + 1),
            );
            plan.seams.insert(
                walker + 15,
                format!(
                    concat!(
                        "uint8_t a = GetMemB(DS, (uint16_t)(1 + wregs[BX])), b = wregs[AX] >> 8; ",
                        "int below = GetMemB(CS, 0x{:x}) == 0x72; ",
                        "uint8_t dest = below ? b : a, src = below ? a : b; CMP_8();"
                    ),
                    walker + 18
                ),
            );
        }
    }
    // Borland passes far pointers to the filename and DOS command tail.
    for at in crate::indirect::overlays(image, &plan.code, &plan.indirect) {
        plan.seams.insert(
            at,
            concat!(
                "dos_overlay(cpu_address(GetMemW(SS, wregs[SP]+2), GetMemW(SS, wregs[SP])), ",
                "cpu_address(GetMemW(SS, wregs[SP]+6), GetMemW(SS, wregs[SP]+4)));"
            )
            .into(),
        );
    }
    for site in sites(image, plan)? {
        let body = match site.service {
            Service::Link { number, ip } => format!("tpc_link_call({number}, {ip});"),
            Service::Interrupt { vector, ah } => {
                // Route the actual register value, including retry paths
                // through a call whose preserved registers are unknown.
                let extra = if ah.unknown { " + unknown" } else { "" };
                format!(
                    "dos_interrupt(0x{vector:02x}); /* AH={:x?}{extra} */",
                    ah.values
                )
            }
            // Read the runtime's BIOS data area without disturbing flags.
            Service::BiosTicks => {
                "bios_refresh_ticks(); wregs[AX] = GetMemW(DS, 0x6c);".to_string()
            }
            Service::CrtPoll => {
                // Sample at the same cost during calibration and Delay.
                let cmp = crate::alu::lower(&plan.code[&site.at]).ok_or("invalid Crt poll")?;
                format!("if (sregs[ES] == 0x40) bios_refresh_ticks(); {cmp}")
            }
        };
        let entries = site.entries;
        let resume = site.resume;
        plan.seams.insert(
            site.at,
            format!("{body} /* entries={entries:x?} resume={resume:x} */"),
        );
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn decode(bytes: &[u8]) -> (Image, Plan) {
        let image = Image {
            code: bytes.to_vec(),
            cs: 0,
            ip: 0,
            relocs: BTreeSet::new(),
        };
        let plan = crate::discover::discover(&image).unwrap();
        (image, plan)
    }

    #[test]
    fn shared_create_open_tail_tracks_both_call_entries() {
        let (image, mut plan) = decode(&[
            0xe8, 4, 0, 0xe8, 5, 0, 0xc3, // call create; call open; ret
            0xb7, 0x3c, 0xeb, 3, // mov bh,3c; jmp shared
            0xbb, 0, 0x3d, // mov bx,3d00
            0x8b, 0xc3, 0xcd, 0x21, 0xfc, 0xc3,
        ]);
        let result = sites(&image, &plan).unwrap();
        let ah = Slice {
            values: BTreeSet::from([0x3c, 0x3d]),
            definitions: BTreeSet::from([7, 11]),
            unknown: false,
        };
        let expected = Site {
            at: 16,
            resume: 18,
            entries: BTreeSet::from([7, 11]),
            service: Service::Interrupt { vector: 0x21, ah },
        };
        assert_eq!(result, [expected]);
        analyze(&image, &mut plan).unwrap();
        assert_eq!(plan.seams.len(), 1);
        assert!(plan.seams[&16].starts_with("dos_interrupt(0x21);"));
    }

    #[test]
    fn ignore_embedded_opcodes_and_preserve_ah_across_al_write() {
        let (image, plan) = decode(&[
            0xba, 0xcd, 0x21, 0xb4, 0x0e, 0xb0, 0x61, 0xcd, 0x10, 0xc3, 0xcd, 0x1a,
        ]);
        let result = sites(&image, &plan).unwrap();
        assert_eq!(result.len(), 1);
        let Service::Interrupt { vector: 0x10, ah } = &result[0].service else {
            panic!()
        };
        assert_eq!(ah.values, BTreeSet::from([0x0e]));
        assert!(!ah.unknown);
    }

    #[test]
    fn retry_after_call_keeps_uncertainty() {
        let (image, plan) = decode(&[0xb4, 0x40, 0xcd, 0x21, 0xe8, 3, 0, 0x72, 0xf9, 0xc3, 0xc3]);
        let result = sites(&image, &plan).unwrap();
        let Service::Interrupt { ah, .. } = &result[0].service else {
            panic!()
        };
        assert_eq!(ah.values, BTreeSet::from([0x40]));
        assert!(ah.unknown);
    }

    fn retry_slice(helper: &[u8], function: u8, alternate_entry: bool) -> Slice {
        let mut bytes = vec![
            0xe8, 4, 0, 0xe8, 5, 0, 0xc3, // call create; call open; ret
            0xb7, function, 0xeb, 3, 0xbb, 0, 0x3d, 0x8b, 0xc3, 0xcd,
            0x21, // MOV AX,BX; INT 21h
            0xfc, 0x72, 1, 0xc3, // CLD; JB error; RET
            0x3c, 4, 0x75, 5, // CMP AL,4; JNE done
            0xe8, 3, 0, 0x72, 0xef, 0xc3, // CALL helper; JB retry; RET
        ];
        bytes.extend(helper);
        let (image, mut plan) = decode(&bytes);
        if alternate_entry {
            plan.indirect.entry(0).or_default().insert(29);
        }
        let site = sites(&image, &plan).unwrap().remove(0);
        let Service::Interrupt { ah, .. } = site.service else {
            panic!()
        };
        ah
    }

    #[test]
    fn retry_preserves_bh_through_saved_bx_and_balanced_close() {
        let helper = [
            0x57, 0x53, 0x74, 6, // PUSH DI; PUSH BX; JE restore
            0x33, 0xdb, 0xe8, 4, 0, 0xf9, // XOR BX,BX; CALL close; STC
            0x5b, 0x5f, 0xc3, // POP BX; POP DI; RET
            0xb4, 0x3e, 0xcd, 0x21, 0xfc, 0xc3,
        ];
        let ah = retry_slice(&helper, 0x3c, false);
        assert_eq!(ah.values, BTreeSet::from([0x3c, 0x3d]));
        assert!(!ah.unknown);
        assert!(retry_slice(&helper, 0x3c, true).unknown);
        assert!(retry_slice(&helper, 0x35, false).unknown);
    }

    #[test]
    fn retry_rejects_partial_restore_and_unbalanced_nested_call() {
        for helper in [
            &[0x53, 0x74, 2, 0x5b, 0xc3, 0x59, 0xc3][..], // one exit pops CX
            &[0x53, 0x5b, 0xb7, 0x40, 0xc3],              // overwrite BH after restore
            &[0x53, 0xe8, 2, 0, 0x5b, 0xc3, 0xc2, 2, 0],  // leaf RET 2
        ] {
            assert!(retry_slice(helper, 0x3c, false).unknown);
        }
    }

    #[test]
    fn crt_word_poll_refreshes_ticks_before_comparing_bx() {
        let (image, mut plan) = decode(&[
            0xbf, 0x6c, 0, 0x26, 0x8b, 0x1d, // DI=6c; MOV BX,ES:[DI]
            0x26, 0x3b, 0x1d, 0x74, 0xfb, 0xc3, // CMP BX,ES:[DI]; JE poll
        ]);
        analyze(&image, &mut plan).unwrap();
        let cmp = crate::alu::lower(&plan.code[&6]).unwrap();
        assert!(plan
            .seams
            .get(&6)
            .is_some_and(|body| body.starts_with(&format!(
                "if (sregs[ES] == 0x40) bios_refresh_ticks(); {cmp}"
            ))));
        let (image, plan) = decode(&[0x26, 0x3b, 0x1d, 0x74, 0, 0xc3]);
        assert!(sites(&image, &plan).unwrap().is_empty());
    }

    #[test]
    fn refresh_ticks_immediately_before_low_word_read() {
        let (image, mut plan) = decode(&[
            0x8c, 0xda, 0xb8, 0x40, 0, 0x8e, 0xd8, // save DS in DX and select BDA
            0xa1, 0x6c, 0, 0x8e, 0xda, 0xc3, // read ticks; restore DS; RET
        ]);
        analyze(&image, &mut plan).unwrap();
        assert_eq!(plan.seams.len(), 1);
        assert_eq!(
            plan.seams[&7].split(" /*").next(),
            Some("bios_refresh_ticks(); wregs[AX] = GetMemW(DS, 0x6c);")
        );
    }

    #[test]
    fn clock_read_requires_constant_unrelocated_bda_segment() {
        let (mut image, plan) = decode(&[0xb8, 0x40, 0, 0x8e, 0xd8, 0xa1, 0x6c, 0, 0xc3]);
        assert_eq!(sites(&image, &plan).unwrap()[0].service, Service::BiosTicks);
        image.relocs.insert(1);
        assert!(sites(&image, &plan).unwrap().is_empty());
        let (image, plan) = decode(&[0xa1, 0x6c, 0, 0xc3]);
        assert!(sites(&image, &plan).unwrap().is_empty());
    }

    #[test]
    fn int86x_dispatches_its_vector_argument() {
        // MOV AX,vector; PUSH AX; CALL int86x; POP AX; RET. The body builds
        // PUSH BP; INT n; POP BP; RETF on its stack.
        let entry = 8;
        let mut code = vec![0xb8, 0x10, 0, 0x50, 0xe8, 1, 0, 0xc3];
        code.extend([
            0x55, 0x8b, 0xec, 0x83, 0xec, 14, 0x56, 0x57, 0x1e, 0x8d, 0x4e, 0xf2, 0x89, 0x4e, 0xfc,
            0x8c, 0x56, 0xfe, 0xc6, 0x46, 0xf2, 0x55, 0xc6, 0x46, 0xf3, 0xcd, 0x8b, 0x46, 6, 0x88,
            0x46, 0xf4, 0xc7, 0x46, 0xf5, 0x5d, 0xcb,
        ]);
        code.resize(entry + 92, 0x90);
        code.extend([0xf8, 0xff, 0x5e, 0xfc, 0xcb]); // CLC; CALL FAR [bp-4]
        let (image, mut plan) = decode(&code);
        analyze(&image, &mut plan).unwrap();
        assert_eq!(plan.seams[&(entry + 93)], "dos_interrupt(16);");
        // PUSH [bp+6]: only the run-time argument names the vector.
        code[..4].copy_from_slice(&[0x90, 0xff, 0x76, 6]);
        let (image, mut plan) = decode(&code);
        analyze(&image, &mut plan).unwrap();
        assert!(plan.seams[&(entry + 93)].contains("dos_interrupt(GetMemB(SS, bp + 6))"));
    }

    #[test]
    fn pushf_far_call_chains_to_a_saved_vector() {
        let (image, mut plan) = decode(&[0x9c, 0xff, 0x1e, 0x34, 0x12, 0xcf]);
        analyze(&image, &mut plan).unwrap();
        assert!(plan.seams[&1].contains("dest_cs = GetMemAbsW(ptr + 2)"));
        crate::verify::verify(&image, &plan).unwrap();
        let (image, mut plan) = decode(&[0xff, 0x1e, 0x34, 0x12, 0xcf]);
        analyze(&image, &mut plan).unwrap();
        assert!(plan.seams.is_empty());
    }
}
