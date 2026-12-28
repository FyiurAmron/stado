//! Recursive discovery in the unrelocated load image. Keep CS:IP until
//! after relative target arithmetic: only IP wraps at a segment boundary.
use crate::{Image, Insn, Op, Opcode, Reg};
use capstone::arch::x86::{ArchMode, X86OperandType};
use capstone::prelude::*;
use std::collections::BTreeMap;

fn linear(cs: u16, ip: u16) -> usize {
    usize::from(cs) * 16 + usize::from(ip)
}

fn decode(cs: &Capstone, data: &[u8], ip: u16, out: &mut Insn) -> Option<()> {
    let insns = cs.disasm_count(data, u64::from(ip), 1).ok()?;
    let insn = insns.first()?;
    let bytes = insn.bytes();
    out.bytes = bytes.to_vec();

    // Inspect raw prefixes: Capstone can silently discard redundant prefixes.
    let mut body = bytes;
    let mut segment = false;
    let mut repeat = false;
    while let [first, rest @ ..] = body {
        match first {
            0x26 | 0x2e | 0x36 | 0x3e if !segment => segment = true,
            0xf2 | 0xf3 if !repeat => repeat = true,
            0x26 | 0x2e | 0x36 | 0x3e | 0x64..=0x67 | 0xf0 | 0xf2 | 0xf3 => return None,
            _ => break,
        }
        body = rest;
    }
    let (opcode, prefixes, body) = crate::x86::decode(insn.id(), bytes)?;
    match body.first()? {
        0x0f if !opcode.is_jcc() => return None,
        0xc4 | 0xc5 | 0x62 if !matches!(opcode, Opcode::Les | Opcode::Lds) => return None,
        _ => {}
    }
    if repeat && !opcode.is_string() {
        return None;
    }
    let ops = match body {
        [0x9a | 0xea, a, b, c, d] => {
            let off = u16::from_le_bytes([*a, *b]);
            let seg = u16::from_le_bytes([*c, *d]);
            vec![Op::Imm(seg.into()), Op::Imm(off.into())]
        }
        // Read signed displacements from the encoding. Capstone's immediate
        // is an absolute branch destination, sometimes already wrapped.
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
                    if !matches!(op.size, 1 | 2)
                        && !(pointer && matches!(op.op_type, X86OperandType::Mem(_)))
                    {
                        return None;
                    }
                    crate::operand::decode(op, pointer)
                })
                .collect::<Option<Vec<_>>>()?
        }
    };
    out.control = opcode.control();
    out.fallthrough = !opcode.terminal();
    out.opcode = opcode;
    out.prefixes = prefixes;
    out.ops = ops;
    Some(())
}

pub fn discover(image: &Image) -> BTreeMap<usize, Insn> {
    let cs = Capstone::new()
        .x86()
        .mode(ArchMode::Mode16)
        .detail(true)
        .build()
        .expect("Capstone x86/16 decoder");
    let mut decoded = BTreeMap::new();
    let mut pending = vec![(image.cs, image.ip)];
    while let Some((seg, ip)) = pending.pop() {
        let at = linear(seg, ip);
        if at >= image.code.len() || decoded.contains_key(&at) {
            continue;
        }
        let mut i = Insn {
            at,
            bytes: vec![image.code[at]],
            opcode: Opcode::Invalid,
            prefixes: Default::default(),
            ops: Vec::new(),
            targets: Vec::new(),
            fallthrough: false,
            control: true,
        };
        let len = 15.min(image.code.len() - at).min(65536 - usize::from(ip));
        if decode(&cs, &image.code[at..at + len], ip, &mut i).is_none() {
            decoded.insert(at, i);
            continue;
        }
        let next = ip.wrapping_add(i.bytes.len() as u16);
        let target = match (i.opcode, i.ops.as_slice()) {
            (Opcode::Lcall | Opcode::Ljmp, [Op::Imm(s), Op::Imm(p)]) => {
                Some((*s as u16, *p as u16))
            }
            (m, [Op::Imm(d)]) if m.conditional() || m == Opcode::Jmp || m == Opcode::Call => {
                Some((seg, next.wrapping_add(*d as u16)))
            }
            _ => None,
        };
        if let Some((s, p)) = target {
            i.targets.push(linear(s, p));
            pending.push((s, p));
        }
        if i.fallthrough {
            pending.push((seg, next));
        }
        decoded.insert(at, i);
    }
    decoded
}

#[cfg(test)]
mod tests {
    use super::*;

    fn image(code: &[u8]) -> Image {
        Image {
            code: code.into(),
            cs: 0,
            ip: 0,
            relocs: Default::default(),
        }
    }

    #[test]
    fn follows_calls_loops_and_jump_but_skips_inline_data() {
        let map = discover(&image(&[
            0xe8, 5, 0, 0x75, 0xfb, 0xeb, 5, 0xff, 0xe2, 0xfe, 0xc3, 0xff, 0xe8, 0xf1, 0xff,
        ]));
        assert_eq!(
            map.keys().copied().collect::<Vec<_>>(),
            [0, 3, 5, 8, 10, 12]
        );
        assert!(map[&0].control && map[&0].fallthrough);
        assert_eq!(map[&0].targets, [8]);
        assert_eq!(map[&3].ops, [Op::Imm(-5)]);
        assert_eq!(map[&3].targets, [0]);
        assert!(!map[&5].fallthrough);
        assert_eq!(map[&8].targets, [8]);
        assert_eq!(map[&12].ops, [Op::Imm(-15)]);
    }

    #[test]
    fn far_call_changes_segment_and_near_jump_wraps_ip() {
        let mut img = image(&[0x9a, 2, 0, 1, 0, 0xcb]);
        img.relocs.insert(3);
        img.code.resize(16 + 65536, 0);
        img.code[18..20].copy_from_slice(&[0xeb, 0xfb]);
        img.code[16 + 65535] = 0xcb;
        let map = discover(&img);
        assert_eq!(map[&0].ops, [Op::Imm(1), Op::Imm(2)]);
        assert_eq!(map[&0].targets, [18]);
        assert_eq!(map[&18].targets, [16 + 65535]);
        assert_eq!(map.len(), 4);
    }

    #[test]
    fn popf_ends_block_but_discovers_successor() {
        let map = discover(&image(&[0x9d, 0xc3]));
        assert!(map[&0].control && map[&0].fallthrough);
        assert_eq!(map[&1].opcode, Opcode::Ret);
        let prefixed = discover(&image(&[0x26, 0x9d, 0xc3]));
        assert_eq!(prefixed[&0].opcode, Opcode::Popf);
        assert_eq!(prefixed[&2].opcode, Opcode::Ret);
    }

    #[test]
    fn indirect_call_and_interrupt_resume_but_indirect_jump_stops() {
        let map = discover(&image(&[0xff, 0xd0, 0xcd, 0x21, 0xff, 0xe3, 0x90]));
        assert_eq!(map.len(), 3);
        assert!(map.values().all(|i| i.control && i.targets.is_empty()));
        assert_eq!(map[&0].ops, [Op::Reg(Reg::AX)]);
        assert!(!map[&4].fallthrough);
    }

    #[test]
    fn preserves_16_bit_addressing_and_explicit_segments() {
        let map = discover(&image(&[0x8b, 0x42, 0xff, 0x26, 0x8a, 0x03, 0x8b, 0x07]));
        let mem = |seg, base, index, disp, width| Op::Mem {
            seg,
            base,
            index,
            disp,
            width,
        };
        assert_eq!(map[&0].ops[1], mem(Reg::SS, Reg::BP, Reg::SI, -1, 2));
        assert_eq!(map[&3].ops[1], mem(Reg::ES, Reg::BP, Reg::DI, 0, 1));
        assert_eq!(map[&6].ops[1], mem(Reg::DS, Reg::BX, Reg::Absent, 0, 2));
    }

    #[test]
    fn preserves_rep_strings_and_normalizes_sign_extensions() {
        let map = discover(&image(&[0xf3, 0xab, 0x98, 0x99]));
        assert_eq!(map[&0].opcode, Opcode::Stosw);
        assert_eq!(map[&0].prefixes.repeat, crate::Repeat::Rep);
        assert_eq!(map[&2].opcode, Opcode::Cbw);
        assert_eq!(map[&3].opcode, Opcode::Cwd);
    }

    #[test]
    fn invalid_or_unsupported_forms_stop_discovery() {
        for bytes in [
            &[0xe8][..],
            &[0x66, 0x90, 0xc3],
            &[0x67, 0x8b, 0x07, 0xc3],
            &[0xf0, 0x01, 0x07, 0xc3],
            &[0xf3, 0x90, 0xc3],
        ] {
            let map = discover(&image(bytes));
            assert_eq!(map.len(), 1);
            assert!(map[&0].opcode == Opcode::Invalid);
            assert!(!map[&0].fallthrough && map[&0].targets.is_empty());
        }
    }
}
