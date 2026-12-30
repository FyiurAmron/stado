//! Direct edges in the relocated flat image. Calls and software interrupts
//! may return. Never treat a selector as a real-mode paragraph address.
use super::{Image, BIG, EXECUTE, PAGE_SIZE};
use crate::{Insn, Op, Plan, Reg, Size};
use capstone::arch::x86::{ArchMode, X86Insn, X86Operand, X86OperandType};
use capstone::prelude::*;
use capstone::InsnGroupType::*;
use std::collections::{BTreeMap, BTreeSet};

#[derive(Default)]
pub(super) struct Walk {
    pub plan: Plan,
    pub calls: Vec<u32>,
    pub jumps: Vec<u32>,
    pub interrupts: BTreeMap<u8, usize>,
    pub table_sizes: BTreeMap<usize, u32>,
    pub callbacks: BTreeSet<usize>,
    pub handlers: BTreeSet<usize>,
    pub thunks: BTreeMap<usize, u32>,
    pub chains: BTreeMap<usize, String>,
}

fn operand(op: X86Operand) -> Result<Op, String> {
    let X86OperandType::Mem(mem) = op.op_type else {
        return crate::operand::decode(op, false).ok_or_else(|| "invalid LE operand".into());
    };
    let base = Reg::from(mem.base());
    let seg = match Reg::from(mem.segment()) {
        Reg::Absent if matches!(base, Reg::EBP | Reg::ESP) => Reg::SS,
        Reg::Absent => Reg::DS,
        other => other,
    };
    Ok(Op::Mem32 {
        seg,
        base,
        index: mem.index().into(),
        scale: mem.scale() as u8,
        disp: mem.disp() as u32,
        width: op.size,
    })
}

fn fetch(image: &Image, pc: u32, bytes: &mut [u8; 15]) -> Result<usize, String> {
    let invalid = || format!("LE direct walk outside mapped 32-bit code at {pc:#010x}");
    let obj = image.object_at(pc).ok_or_else(invalid)?;
    let offset = (pc - obj.base) as usize;
    if obj.flags & (BIG | EXECUTE) != (BIG | EXECUTE) {
        return Err(invalid());
    }
    let pages = &image.pages[obj.pages.clone()];
    let valid = |at: usize| {
        pages
            .get(at / PAGE_SIZE)
            .is_some_and(|p| at % PAGE_SIZE < p.file_len)
    };
    if !valid(offset) {
        return Err(invalid());
    }
    let len = (offset..offset + bytes.len())
        .take_while(|&at| valid(at))
        .count();
    Ok(image.read(obj, offset, &mut bytes[..len]))
}

pub(super) fn walk(image: &Image) -> Result<Walk, String> {
    let mut walk = Walk::default();
    follow(image, &mut walk, vec![image.entry.linear])?;
    Ok(walk)
}

pub(super) fn decoder() -> Result<Capstone, String> {
    Capstone::new()
        .x86()
        .mode(ArchMode::Mode32)
        .detail(true)
        .build()
        .map_err(|e| e.to_string())
}

// An interrupt entry saves the general registers and all four data segments.
// Check the registers, including uniqueness, independently of the save order.
pub(super) fn handler(cs: &Capstone, bytes: &[u8]) -> bool {
    let Ok(insns) = cs.disasm_count(bytes, 0, 5) else {
        return false;
    };
    let Some((first, rest)) = insns.split_first() else {
        return false;
    };
    if X86Insn::from(first.id().0) != X86Insn::X86_INS_PUSHAL || rest.len() != 4 {
        return false;
    }
    let mut needed = BTreeSet::from([Reg::DS, Reg::ES, Reg::FS, Reg::GS]);
    rest.iter().all(|i| {
        if X86Insn::from(i.id().0) != X86Insn::X86_INS_PUSH {
            return false;
        }
        let Ok(detail) = cs.insn_detail(i) else {
            return false;
        };
        let arch = detail.arch_detail();
        let Some(op) = arch.x86().and_then(|x| x.operands().next()) else {
            return false;
        };
        matches!(op.op_type, X86OperandType::Reg(r) if needed.remove(&r.into()))
    })
}

pub(super) fn follow(image: &Image, walk: &mut Walk, mut pending: Vec<u32>) -> Result<(), String> {
    use X86Insn::*;
    let cs = decoder()?;
    walk.plan
        .roots
        .extend(pending.iter().map(|&pc| pc as usize));
    while let Some(pc) = pending.pop() {
        let at = pc as usize;
        if walk.plan.code.contains_key(&at) {
            continue;
        }
        let mut bytes = [0; 15];
        let len = fetch(image, pc, &mut bytes)?;
        let raw = cs
            .disasm_count(&bytes[..len], u64::from(pc), 1)
            .map_err(|e| e.to_string())?;
        let insn = raw
            .first()
            .ok_or_else(|| format!("cannot decode 32-bit LE code at {pc:#010x}"))?;
        let id = X86Insn::from(insn.id().0);
        let detail = cs.insn_detail(insn).map_err(|e| e.to_string())?;
        let arch = detail.arch_detail();
        let x86 = arch.x86().ok_or("missing LE instruction detail")?;
        let (mut opcode, prefixes, body) =
            crate::x86::decode_mode(insn.id(), insn.bytes(), Size::Dword)
                .ok_or("missing LE opcode")?;
        if id == X86_INS_IRETD {
            opcode = crate::Opcode::Iret;
        }
        // Capstone can report FF /3 and /5 as near transfers in Mode32.
        if let [0xff, modrm, ..] = body {
            match modrm & 0x38 {
                0x18 => opcode = crate::Opcode::Lcall,
                0x28 => opcode = crate::Opcode::Ljmp,
                _ => {}
            }
        }
        let ops = x86.operands().map(operand).collect::<Result<Vec<_>, _>>()?;
        let mut targets = Vec::new();
        let group = |g| detail.groups().contains(&InsnGroupId(g as u8));
        if opcode == crate::Opcode::Ljmp
            || (opcode == crate::Opcode::Lcall && !matches!(ops.as_slice(), [Op::Mem32 { .. }]))
        {
            return Err(format!("unsupported LE far transfer at {pc:#010x}"));
        }
        if group(CS_GRP_BRANCH_RELATIVE) || group(CS_GRP_CALL) || group(CS_GRP_JUMP) {
            match ops.as_slice() {
                [Op::Imm(target)] => {
                    // Capstone resolved the displacement against the flat PC.
                    let mask = if x86.prefix()[2] == 0x66 {
                        0xffff
                    } else {
                        u32::MAX
                    };
                    let dest = *target as u32 & mask;
                    pending.push(dest);
                    targets.push(dest as usize);
                }
                [Op::Reg(_) | Op::Mem32 { .. }] if opcode.is_call() => {
                    walk.calls.push(pc);
                }
                [Op::Reg(_) | Op::Mem32 { .. }] if id == X86_INS_JMP => {
                    walk.jumps.push(pc);
                }
                _ => return Err(format!("unsupported LE branch at {pc:#010x}")),
            }
        }
        if id == X86_INS_INT {
            *walk
                .interrupts
                .entry(insn.bytes()[insn.bytes().len() - 1])
                .or_default() += 1;
        }
        // An INT 21h exactly at the object limit must be proved to terminate
        // by the verifier. Otherwise keep its successor as a possible return.
        let at_limit = insn.bytes().len() == len;
        let fallthrough = !group(CS_GRP_RET)
            && !group(CS_GRP_IRET)
            && !matches!(id, X86_INS_JMP | X86_INS_INT3 | X86_INS_HLT | X86_INS_UD2)
            && !(id == X86_INS_INT && at_limit);
        if fallthrough {
            let next = pc
                .checked_add(insn.bytes().len() as u32)
                .ok_or("LE fallthrough overflow")?;
            if opcode.is_call() {
                walk.plan.roots.insert(next as usize);
            }
            pending.push(next);
        }
        walk.plan.code.insert(
            at,
            Insn {
                at,
                bytes: insn.bytes().to_vec(),
                opcode,
                prefixes,
                ops,
                targets,
                control: opcode.control(),
                fallthrough,
            },
        );
    }
    Ok(())
}
