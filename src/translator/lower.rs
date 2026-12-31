//! Emit statements for a relocated instruction. The caller has advanced IP.
use crate::{fpu, operand, Insn, Op, Opcode, Reg, Repeat, Size};

fn far_transfer(call: bool, ops: &[Op]) -> Option<String> {
    let target = match ops {
        [Op::Imm(seg), Op::Imm(off)] => {
            let seg = u16::try_from(*seg).ok()?;
            let off = u16::try_from(*off).ok()?;
            format!("uint16_t dest_ip = {off}, dest_cs = {seg};")
        }
        [mem @ Op::Mem { seg, width: 4, .. }] => {
            // Read the complete pointer before a push can overwrite it.
            let seg = crate::operand::segment(*seg)?;
            let off = operand::address(mem)?;
            format!(
                "uint32_t ptr = sregs[{seg}] * 16u + {off}; \
                 uint16_t dest_ip = GetMemAbsW(ptr), dest_cs = GetMemAbsW(ptr + 2);"
            )
        }
        _ => return None,
    };
    let save = if call {
        "PushWord(sregs[CS]); PushWord(ip); "
    } else {
        ""
    };
    Some(format!("{target} {save}ip = dest_ip; sregs[CS] = dest_cs;"))
}

pub(crate) fn string_op(i: &Insn) -> Option<String> {
    let seg = match i.prefixes.segment {
        Reg::Absent => "DS",
        reg => operand::segment(reg)?,
    };
    let rep = match i.prefixes.repeat {
        Repeat::None => 0,
        Repeat::Rep | Repeat::Repe => 1,
        Repeat::Repne => 2,
    };
    if i.opcode == Opcode::Xlatb && rep == 0 {
        Some(format!(
            "SetModRMRegB(0, GetMemB({seg}, (uint16_t)(wregs[BX] + GetModRMRegB(0))));"
        ))
    } else if i.opcode.is_string() {
        Some(format!("str_{}({seg}, {rep});", i.opcode))
    } else {
        None
    }
}

fn dword(op: &Op) -> Option<&'static str> {
    let Op::Reg(r) = op else { return None };
    crate::i386::register(*r)
}

fn port(op: &Op) -> Option<String> {
    match op {
        Op::Imm(
            n @ (2
            | 3
            | 8
            | 0x0a..=0x0c
            | 0x20
            | 0x21
            | 0x40
            | 0x42
            | 0x43
            | 0x60
            | 0x61
            | 0x83
            | 0xa0
            | 0xa1
            | 0xf0
            | 0xf1),
        ) => Some(n.to_string()),
        Op::Reg(r) if *r == Reg::DX => Some("wregs[DX]".into()),
        _ => None,
    }
}

pub fn lower(i: &Insn) -> Option<String> {
    lower_image(i, false)
}

/// `x87` selects a working coprocessor for the whole image (`Plan::x87`).
/// Otherwise the presence probe must fail.
pub fn lower_image(i: &Insn, x87: bool) -> Option<String> {
    if i.opcode == Opcode::Invalid
        || i.bytes.is_empty()
        || i.prefixes.lock
        || i.prefixes.address != Size::Word
        || (i.prefixes.repeat != Repeat::None && !i.opcode.is_string())
    {
        return None;
    }
    if i.prefixes.operand == Size::Dword {
        return lower_dword(i).or_else(|| crate::i386::lower(i));
    }
    if x87 {
        if let Some(code) = fpu::lower(i) {
            return Some(code);
        }
    }
    if let Some(code) = crate::data_transfer::lower(i)
        .or_else(|| crate::alu::lower(i))
        .or_else(|| crate::branch::lower(i))
        .or_else(|| crate::i386::lower(i))
    {
        return Some(code);
    }
    let body = match (i.opcode, i.ops.as_slice()) {
        (Opcode::In, [Op::Reg(Reg::AX), Op::Imm(0x40)]) => {
            "wregs[AX] = port_in(0x40) | 0xff00u;".into()
        }
        (Opcode::Out, [Op::Reg(Reg::DX), Op::Reg(Reg::AX)]) => {
            "port_out(wregs[DX], (uint8_t)wregs[AX]); port_out(wregs[DX]+1, wregs[AX] >> 8);".into()
        }
        (Opcode::In, [Op::Reg(Reg::AX), Op::Reg(Reg::DX)]) => {
            "uint8_t low = port_in(wregs[DX]); wregs[AX] = low | port_in(wregs[DX]+1) << 8;".into()
        }
        (Opcode::In, [Op::Reg(r), p]) if *r == Reg::AL => {
            format!("SetModRMRegB(0, port_in({}));", port(p)?)
        }
        (Opcode::Out, [p, Op::Reg(r)]) if *r == Reg::AL => {
            format!("port_out({}, GetModRMRegB(0));", port(p)?)
        }
        (Opcode::Lcall | Opcode::Ljmp, ops) => far_transfer(i.opcode == Opcode::Lcall, ops)?,
        (Opcode::Retf, []) => "ip = PopWord(); sregs[CS] = PopWord();".into(),
        (Opcode::Retf, [Op::Imm(count)]) => {
            let count = u16::try_from(*count).ok()?;
            format!("ip = PopWord(); sregs[CS] = PopWord(); wregs[SP] += {count};")
        }
        (Opcode::Iret, []) => "ip = PopWord(); sregs[CS] = PopWord(); do_popf();".into(),
        (Opcode::Int, [Op::Imm(n @ 0..=255)]) => format!("dos_interrupt({n});"),
        (Opcode::Int3, []) => "dos_interrupt(3);".into(),
        (Opcode::Into, []) => "if (OF) dos_interrupt(4);".into(),
        (name @ (Opcode::Div | Opcode::Idiv), [src]) => {
            let suffix = match operand::width(src)? {
                1 => 'b',
                2 => 'w',
                _ => return None,
            };
            let value = operand::read(src)?;
            format!("i_{name}{suffix}({value});")
        }
        // No coprocessor is attached. The x87 presence probe leaves its
        // sentinel word intact.
        (Opcode::Fninit, [])
        | (Opcode::Fnstcw, [Op::Mem { width: 2, .. }])
        | (Opcode::Wait, []) => "/* no x87 */".into(),
        _ => return fpu::lower(i).or_else(|| Some(format!("{{ {} }}", string_op(i)?))),
    };
    Some(format!("{{ {body} }}"))
}

fn lower_dword(i: &Insn) -> Option<String> {
    let body = match (i.opcode, i.ops.as_slice()) {
        (Opcode::Shl, [dst, Op::Imm(16)]) => format!("shift16_left({}, 0);", dword(dst)?),
        (Opcode::Shld, [dst, src, Op::Imm(16)]) => format!(
            "shift16_left({}, high_words[{}]);",
            dword(dst)?,
            dword(src)?
        ),
        (Opcode::Shrd, [dst, src, Op::Imm(16)]) => {
            format!("shift16_right({}, wregs[{}]);", dword(dst)?, dword(src)?)
        }
        (Opcode::Imul, [src]) => format!("imul32(reg32({}));", dword(src)?),
        (Opcode::Idiv, [src]) => format!("idiv32(reg32({}));", dword(src)?),
        (Opcode::Mov, [dst, src]) => format!("set32({}, reg32({}));", dword(dst)?, dword(src)?),
        (Opcode::Cdq, []) => "set32(DX, -(reg32(AX) >> 31));".into(),
        _ => return None,
    };
    Some(format!("{{ {body} }}"))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::Image;

    fn emit(bytes: &[u8]) -> Option<String> {
        let image = Image {
            code: bytes.to_vec(),
            cs: 0,
            ip: 0,
            relocs: Default::default(),
        };
        lower(&crate::decode::discover(&image)[&0])
    }

    #[test]
    fn far_targets_and_stack_order() {
        let call = emit(&[0x9a, 2, 0, 0x10, 0x10]).unwrap();
        assert!(call.contains("dest_ip = 2, dest_cs = 4112;"));
        assert!(call.contains("PushWord(sregs[CS]); PushWord(ip); ip = dest_ip;"));
        let indirect = emit(&[0x36, 0xff, 0x1f]).unwrap();
        assert!(indirect.contains("sregs[SS] * 16u"));
        assert!(indirect.find("GetMemAbsW(ptr + 2)").unwrap() < indirect.find("PushWord").unwrap());
        for jmp in [&[0xea, 2, 0, 1, 0][..], &[0xff, 0x2f]] {
            assert!(!emit(jmp).unwrap().contains("PushWord"));
        }
        assert_eq!(
            emit(&[0xca, 6, 0]).unwrap(),
            "{ ip = PopWord(); sregs[CS] = PopWord(); wregs[SP] += 6; }"
        );
        assert_eq!(
            emit(&[0xcf]).unwrap(),
            "{ ip = PopWord(); sregs[CS] = PopWord(); do_popf(); }"
        );
    }

    #[test]
    fn source_override_and_repeat_condition_are_independent() {
        for (bytes, code) in [
            (&[0x26, 0xad][..], "str_lodsw(ES, 0)"),
            (&[0xf3, 0x2e, 0xa4], "str_movsb(CS, 1)"),
            (&[0x36, 0xf2, 0xa7], "str_cmpsw(SS, 2)"),
            (&[0xf2, 0xae], "str_scasb(DS, 2)"),
            (&[0xf3, 0xab], "str_stosw(DS, 1)"),
            (&[0x6e], "str_outsb(DS, 0)"),
            (&[0xf3, 0x2e, 0x6e], "str_outsb(CS, 1)"),
            (&[0x26, 0xd7], "GetMemB(ES,"),
        ] {
            assert!(emit(bytes).unwrap().contains(code));
        }
    }

    #[test]
    fn synchronous_interrupts_and_division() {
        assert_eq!(emit(&[0xcd, 0x21]).unwrap(), "{ dos_interrupt(33); }");
        let aam = emit(&[0xd4, 16]).unwrap();
        assert!(aam.contains("al / 16") && aam.contains("al % 16"));
        assert!(emit(&[0xd4, 0]).is_none());
        assert_eq!(emit(&[0xcc]).unwrap(), "{ dos_interrupt(3); }");
        for (bytes, code) in [
            ([0xf6, 0xf1], "i_divb(GetModRMRegB(8))"),
            ([0xf7, 0xf1], "i_divw(wregs[CX])"),
            ([0xf6, 0xff], "i_idivb(GetModRMRegB(56))"),
            ([0xf7, 0x3f], "i_idivw(GetMemW(DS,"),
        ] {
            assert!(emit(&bytes).unwrap().contains(code));
        }
    }

    #[test]
    fn absent_x87_probe_only() {
        for probe in [&[0xdb, 0xe3][..], &[0xd9, 0x3f], &[0x9b]] {
            assert_eq!(emit(probe).unwrap(), "{ /* no x87 */ }");
        }
    }
}
