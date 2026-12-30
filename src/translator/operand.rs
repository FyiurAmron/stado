//! C expressions for the native runtime.
use crate::{Op, Reg};
use capstone::arch::x86::{X86Operand, X86OperandType};

pub fn decode(op: X86Operand, pointer: bool) -> Option<Op> {
    match op.op_type {
        X86OperandType::Reg(id) => Some(Op::Reg(id.into())),
        X86OperandType::Imm(n) => Some(Op::Imm(n)),
        X86OperandType::Mem(mem) => {
            let base = Reg::from(mem.base());
            let seg = match Reg::from(mem.segment()) {
                Reg::Absent if base == Reg::BP => Reg::SS,
                Reg::Absent => Reg::DS,
                segment => segment,
            };
            Some(Op::Mem {
                seg,
                base,
                index: mem.index().into(),
                disp: mem.disp(),
                // LDS/LES report the register width, not the full pointer.
                width: if pointer { 4 } else { op.size },
            })
        }
        X86OperandType::Invalid => None,
    }
}

// GetModRMRegB and SetModRMRegB take the register in ModR/M bits 3..5.
fn byte_reg(reg: Reg) -> Option<u8> {
    Some(match reg {
        Reg::AL => 0,
        Reg::CL => 8,
        Reg::DL => 16,
        Reg::BL => 24,
        Reg::AH => 32,
        Reg::CH => 40,
        Reg::DH => 48,
        Reg::BH => 56,
        _ => return None,
    })
}

pub fn segment(reg: Reg) -> Option<&'static str> {
    Some(match reg {
        Reg::ES => "ES",
        Reg::CS => "CS",
        Reg::SS => "SS",
        Reg::DS => "DS",
        Reg::FS => "FS",
        Reg::GS => "GS",
        _ => return None,
    })
}

fn word_reg(reg: Reg) -> Option<&'static str> {
    Some(match reg {
        Reg::AX => "wregs[AX]",
        Reg::CX => "wregs[CX]",
        Reg::DX => "wregs[DX]",
        Reg::BX => "wregs[BX]",
        Reg::SP => "wregs[SP]",
        Reg::BP => "wregs[BP]",
        Reg::SI => "wregs[SI]",
        Reg::DI => "wregs[DI]",
        Reg::ES => "sregs[ES]",
        Reg::CS => "sregs[CS]",
        Reg::SS => "sregs[SS]",
        Reg::DS => "sregs[DS]",
        Reg::FS => "sregs[FS]",
        Reg::GS => "sregs[GS]",
        _ => return None,
    })
}

pub fn width(op: &Op) -> Option<u8> {
    match op {
        Op::Reg(name) if byte_reg(*name).is_some() => Some(1),
        Op::Reg(name) => word_reg(*name).map(|_| 2),
        Op::Mem { width, .. } | Op::Mem32 { width, .. } if matches!(width, 1 | 2) => Some(*width),
        _ => None,
    }
}

/// LEA and memory accesses wrap the offset before adding the segment base.
pub fn address(op: &Op) -> Option<String> {
    if let Op::Mem32 {
        base,
        index,
        scale,
        disp,
        ..
    } = *op
    {
        let mut sum = format!("{disp:#x}u");
        if base != Reg::Absent {
            sum += &format!(" + reg32({})", crate::i386::register(base)?);
        }
        if index != Reg::Absent {
            if !matches!(scale, 1 | 2 | 4 | 8) {
                return None;
            }
            sum += &format!(" + reg32({}) * {scale}u", crate::i386::register(index)?);
        }
        return Some(format!("({sum})"));
    }
    let Op::Mem {
        base, index, disp, ..
    } = op
    else {
        return None;
    };
    let mut sum = format!("{:#06x}", *disp as u16);
    match (*base, *index) {
        (Reg::Absent, Reg::Absent) => {}
        (Reg::BX | Reg::BP | Reg::SI | Reg::DI, Reg::Absent) => {
            sum += &format!(" + {}", word_reg(*base)?)
        }
        (Reg::Absent, Reg::SI | Reg::DI) => sum += &format!(" + {}", word_reg(*index)?),
        (Reg::BX | Reg::BP, Reg::SI | Reg::DI) => {
            sum += &format!(" + {} + {}", word_reg(*base)?, word_reg(*index)?);
        }
        _ => return None,
    }
    Some(format!("(uint16_t)({sum})"))
}

fn memory(op: &Op) -> Option<(char, String)> {
    let Op::Mem { seg, width, .. } = op else {
        return None;
    };
    let suffix = match width {
        1 => 'B',
        2 => 'W',
        _ => return None,
    };
    Some((suffix, format!("{}, {}", segment(*seg)?, address(op)?)))
}

pub fn read(op: &Op) -> Option<String> {
    match op {
        Op::Reg(name) => match byte_reg(*name) {
            Some(code) => Some(format!("GetModRMRegB({code})")),
            None => word_reg(*name).map(str::to_owned),
        },
        Op::Imm(value) if (-32768..=65535).contains(value) => Some(format!("({value})")),
        Op::Imm(_) => None,
        Op::Mem { .. } => {
            let (suffix, args) = memory(op)?;
            Some(format!("GetMem{suffix}({args})"))
        }
        Op::Mem32 { seg, width, .. } if matches!(width, 1 | 2 | 4) => Some(format!(
            "pm_read({}, {}, {width})",
            segment(*seg)?,
            address(op)?
        )),
        Op::Mem32 { .. } => None,
    }
}

pub fn write(op: &Op, value: &str) -> Option<String> {
    match op {
        Op::Reg(name) if *name == Reg::CS => None,
        Op::Reg(name) => match byte_reg(*name) {
            Some(code) => Some(format!("SetModRMRegB({code}, (uint8_t)({value}));")),
            None => Some(format!("{} = (uint16_t)({value});", word_reg(*name)?)),
        },
        Op::Imm(_) => None,
        Op::Mem { .. } => {
            let (suffix, args) = memory(op)?;
            let bits = width(op)? * 8;
            Some(format!("SetMem{suffix}({args}, (uint{bits}_t)({value}));"))
        }
        Op::Mem32 { seg, width, .. } if matches!(width, 1 | 2 | 4) => Some(format!(
            "pm_write({}, {}, {width}, {value});",
            segment(*seg)?,
            address(op)?
        )),
        Op::Mem32 { .. } => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn mem(seg: Reg, base: Reg, index: Reg, width: u8) -> Op {
        Op::Mem {
            seg,
            base,
            index,
            disp: -2,
            width,
        }
    }

    #[test]
    fn byte_aliases_use_modrm_reg_field() {
        for (reg, code) in [(Reg::AL, 0), (Reg::BL, 24), (Reg::AH, 32), (Reg::BH, 56)] {
            let op = Op::Reg(reg);
            assert_eq!(width(&op), Some(1));
            assert_eq!(read(&op).unwrap(), format!("GetModRMRegB({code})"));
            assert_eq!(
                write(&op, "x + 1").unwrap(),
                format!("SetModRMRegB({code}, (uint8_t)(x + 1));")
            );
        }
    }

    #[test]
    fn overrides_affect_memory_but_not_lea() {
        let op = mem(Reg::ES, Reg::BP, Reg::DI, 2);
        let off = "(uint16_t)(0xfffe + wregs[BP] + wregs[DI])";
        assert_eq!(address(&op).unwrap(), off);
        assert_eq!(read(&op).unwrap(), format!("GetMemW(ES, {off})"));
        assert_eq!(
            write(&op, "x").unwrap(),
            format!("SetMemW(ES, {off}, (uint16_t)(x));")
        );
        assert_eq!(
            read(&mem(Reg::DS, Reg::Absent, Reg::Absent, 1)).unwrap(),
            "GetMemB(DS, (uint16_t)(0xfffe))"
        );
    }

    #[test]
    fn signed_immediates_and_word_registers() {
        let imm = Op::Imm(-1);
        assert_eq!(width(&imm), None);
        assert_eq!(write(&imm, "0"), None);
        let sp = Op::Reg(Reg::SP);
        assert_eq!(width(&sp), Some(2));
        assert_eq!(
            write(&sp, &read(&imm).unwrap()).unwrap(),
            "wregs[SP] = (uint16_t)((-1));"
        );
        let cs = Op::Reg(Reg::CS);
        assert_eq!(read(&cs).unwrap(), "sregs[CS]");
        assert_eq!(write(&cs, "0"), None);
    }

    #[test]
    fn unsupported_operands_decline() {
        for op in [
            Op::Reg(Reg::EAX),
            mem(Reg::Other(0), Reg::BX, Reg::Absent, 1),
            mem(Reg::DS, Reg::SP, Reg::Absent, 2),
            mem(Reg::SS, Reg::BP, Reg::BX, 2),
            mem(Reg::DS, Reg::SI, Reg::Absent, 4),
            Op::Imm(65536),
        ] {
            assert_eq!(read(&op), None);
            assert_eq!(write(&op, "0"), None);
        }
    }
}
