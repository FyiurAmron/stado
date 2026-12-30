//! 386 instructions with 16-bit addressing: 32-bit operands and the 0F
//! opcodes that also have word or byte forms. Helpers are in i386.h.

use crate::{operand, Insn, Op, Opcode, Reg, Size};

/// Index of a 32-bit register in `wregs` and `high_words`.
pub fn register(reg: Reg) -> Option<&'static str> {
    Some(match reg {
        Reg::EAX => "AX",
        Reg::EBX => "BX",
        Reg::ECX => "CX",
        Reg::EDX => "DX",
        Reg::ESP => "SP",
        Reg::EBP => "BP",
        Reg::ESI => "SI",
        Reg::EDI => "DI",
        _ => return None,
    })
}

fn width(op: &Op) -> Option<u8> {
    match op {
        Op::Reg(r) if register(*r).is_some() => Some(4),
        Op::Mem { width: 4, .. } | Op::Mem32 { width: 4, .. } => Some(4),
        _ if crate::data_transfer::segment(op) => None,
        _ => operand::width(op),
    }
}

fn location(op: &Op) -> Option<String> {
    let Op::Mem { seg, .. } = op else { return None };
    Some(format!(
        "{}, {}",
        operand::segment(*seg)?,
        operand::address(op)?
    ))
}

pub(crate) fn read(op: &Op) -> Option<String> {
    match op {
        Op::Imm(n) => Some(format!("{}u", *n as u32)),
        Op::Reg(r) if register(*r).is_some() => Some(format!("reg32({})", register(*r)?)),
        Op::Mem { width: 4, .. } => Some(format!("GetMemL({})", location(op)?)),
        _ => operand::read(op),
    }
}

pub(crate) fn write(op: &Op, value: &str) -> Option<String> {
    match op {
        Op::Reg(r) if register(*r).is_some() => Some(format!("set32({}, {value});", register(*r)?)),
        Op::Mem { width: 4, .. } => Some(format!("SetMemL({}, {value});", location(op)?)),
        _ => operand::write(op, value),
    }
}

fn count(op: &Op) -> Option<String> {
    match op {
        Op::Imm(n) => Some((*n as u8).to_string()),
        Op::Reg(Reg::CL) => operand::read(op),
        _ => None,
    }
}

// BT and its variants: a register index into memory selects bits outside
// the operand, with a signed displacement in units of the operand size.
fn bit(name: Opcode, dst: &Op, index: &Op) -> Option<String> {
    let size = width(dst).filter(|w| *w > 1)?;
    let bits = 8 * u32::from(size);
    let update = match name {
        Opcode::Bts => "value | mask",
        Opcode::Btr => "value & ~mask",
        Opcode::Btc => "value ^ mask",
        _ => "",
    };
    let index_value = match index {
        Op::Imm(n) => (*n as u32 % bits).to_string(),
        _ if width(index)? == size => read(index)?,
        _ => return None,
    };
    let mask = format!(
        "uint32_t index = {index_value}, mask = 1u << (index & {});",
        bits - 1
    );
    if let (Op::Mem { seg, .. }, Op::Reg(_)) = (dst, index) {
        let seg = operand::segment(*seg)?;
        let off = operand::address(dst)?;
        let suffix = if size == 4 { 'L' } else { 'W' };
        let shift = if size == 4 { 5 } else { 4 };
        let store = if update.is_empty() {
            String::new()
        } else {
            format!(" SetMem{suffix}({seg}, off, {update});")
        };
        return Some(format!(
            "{mask} uint16_t off = {off} + ((int{bits}_t)index >> {shift}) * {size}; \
             uint32_t value = GetMem{suffix}({seg}, off); CF = (value & mask) != 0;{store}"
        ));
    }
    let store = if update.is_empty() {
        String::new()
    } else {
        format!(" {}", write(dst, update)?)
    };
    Some(format!(
        "{mask} uint32_t value = {}; CF = (value & mask) != 0;{store}",
        read(dst)?
    ))
}

/// Forms shared by the word and dword operand sizes.
fn extended(i: &Insn) -> Option<String> {
    Some(match (i.opcode, i.ops.as_slice()) {
        (Opcode::Movzx, [dst, src]) if width(dst)? > width(src)? => write(dst, &read(src)?)?,
        (Opcode::Movsx, [dst, src]) if width(dst)? > width(src)? => {
            let bits = 8 * width(src)?;
            write(dst, &format!("(int{bits}_t){}", read(src)?))?
        }
        (name @ (Opcode::Bt | Opcode::Bts | Opcode::Btr | Opcode::Btc), [dst, index]) => {
            bit(name, dst, index)?
        }
        (name @ (Opcode::Bsf | Opcode::Bsr), [dst, src]) if width(dst)? == width(src)? => {
            let reverse = u8::from(name == Opcode::Bsr);
            write(
                dst,
                &format!("bit_scan({}, {}, {reverse})", read(src)?, read(dst)?),
            )?
        }
        (Opcode::Setcc, [dst]) if width(dst)? == 1 => {
            let [.., code] = i
                .bytes
                .get(..=i.bytes.iter().position(|b| *b == 0x0f)? + 1)?
            else {
                return None;
            };
            write(dst, &format!("({})", crate::branch::condition_code(*code)))?
        }
        (name @ (Opcode::Shld | Opcode::Shrd), [dst, src, n]) if width(dst)? == width(src)? => {
            let value = format!(
                "{name}({}, {}, {}, {})",
                read(dst)?,
                read(src)?,
                count(n)?,
                8 * width(dst)?
            );
            write(dst, &value)?
        }
        (Opcode::Imul, [dst, src]) if width(dst)? == width(src)? => {
            let helper = match width(dst)? {
                2 => "imul_word",
                4 => "imul32_2",
                _ => return None,
            };
            write(dst, &format!("{helper}({}, {})", read(dst)?, read(src)?))?
        }
        _ => return None,
    })
}

pub fn lower(i: &Insn) -> Option<String> {
    if let Some(body) = extended(i) {
        return Some(format!("{{ {body} }}"));
    }
    if i.prefixes.operand != Size::Dword {
        return None;
    }
    // The prefix does not affect byte operations.
    if i.opcode.is_string() || i.ops.first().and_then(width) == Some(1) {
        let mut word = i.clone();
        word.prefixes.operand = Size::Word;
        return if i.opcode.is_string() {
            crate::lower::string_op(&word).map(|body| format!("{{ {body} }}"))
        } else {
            crate::lower::lower(&word)
        };
    }
    let long = |op: &Op| matches!(op, Op::Imm(_)) || width(op) == Some(4);
    let body = match (i.opcode, i.ops.as_slice()) {
        // Only the low word of a segment register transfer is significant.
        (Opcode::Mov, [Op::Reg(r), src]) if operand::segment(*r).is_some() && *r != Reg::CS => {
            let Op::Reg(_) = src else { return None };
            format!("{} (uint16_t){};", segment_store(*r)?, read(src)?)
        }
        (Opcode::Mov, [dst @ Op::Reg(_), src]) if crate::data_transfer::segment(src) => {
            write(dst, &operand::read(src)?)?
        }
        (Opcode::Mov, [dst, src]) if width(dst)? == 4 && long(src) => write(dst, &read(src)?)?,
        (Opcode::Lea, [dst, src]) if width(dst)? == 4 => write(dst, &operand::address(src)?)?,
        (Opcode::Xchg, [a, b]) if width(a)? == 4 && width(b)? == 4 => {
            // Store memory before changing any register used in its address.
            let (dst, reg) = if matches!(a, Op::Mem { .. } | Op::Mem32 { .. }) {
                (a, b)
            } else {
                (b, a)
            };
            format!(
                "uint32_t saved = {}; {} {}",
                read(dst)?,
                write(dst, &read(reg)?)?,
                write(reg, "saved")?
            )
        }
        (Opcode::Push, [src]) if long(src) => format!("PushLong({});", read(src)?),
        (Opcode::Push, [src]) if crate::data_transfer::segment(src) => {
            format!("PushLong({});", operand::read(src)?)
        }
        (Opcode::Pop, [dst]) if width(dst) == Some(4) => write(dst, "PopLong()")?,
        (Opcode::Pop, [Op::Reg(r)]) if *r != Reg::CS => {
            format!("{} PopLong();", segment_store(*r)?)
        }
        (Opcode::Pushal, []) => "i_pushal();".into(),
        (Opcode::Popal, []) => "i_popal();".into(),
        (Opcode::Pushfd, []) => "PushLong(CompressFlags());".into(),
        // Keep flag restoration at the end of a basic block.
        (Opcode::Popfd, []) if i.control => "i_popfd();".into(),
        (Opcode::Leave, []) => "wregs[SP] = wregs[BP]; set32(BP, PopLong());".into(),
        (Opcode::Cwde, []) => "set32(AX, (int16_t)wregs[AX]);".into(),
        (
            name @ (Opcode::Add
            | Opcode::Adc
            | Opcode::Sub
            | Opcode::Sbb
            | Opcode::Cmp
            | Opcode::And
            | Opcode::Or
            | Opcode::Xor
            | Opcode::Test),
            [dst, src],
        ) if width(dst)? == 4 && long(src) => {
            let (a, b) = (read(dst)?, read(src)?);
            let value = match name {
                Opcode::Add => format!("add32({a}, {b}, 0)"),
                Opcode::Adc => format!("add32({a}, {b}, !!CF)"),
                Opcode::Sub | Opcode::Cmp => format!("sub32({a}, {b}, 0)"),
                Opcode::Sbb => format!("sub32({a}, {b}, !!CF)"),
                Opcode::Or => format!("logic32({a} | {b})"),
                Opcode::Xor => format!("logic32({a} ^ {b})"),
                _ => format!("logic32({a} & {b})"),
            };
            if matches!(name, Opcode::Cmp | Opcode::Test) {
                format!("{value};")
            } else {
                write(dst, &value)?
            }
        }
        (name, [dst]) if width(dst)? == 4 => {
            let a = read(dst)?;
            match name {
                Opcode::Inc => write(dst, &format!("inc32({a}, 0)"))?,
                Opcode::Dec => write(dst, &format!("inc32({a}, 1)"))?,
                Opcode::Neg => write(dst, &format!("sub32(0, {a}, 0)"))?,
                Opcode::Not => write(dst, &format!("~{a}"))?,
                Opcode::Mul => format!("mul32({a});"),
                Opcode::Imul => format!("imul32({a});"),
                Opcode::Div => format!("div32({a});"),
                Opcode::Idiv => format!("idiv32({a});"),
                _ => return None,
            }
        }
        (Opcode::Imul, [dst, src, Op::Imm(n)]) if width(dst)? == 4 && width(src)? == 4 => {
            write(dst, &format!("imul32_2({}, {})", read(src)?, *n as i32))?
        }
        (name, [dst, n]) if width(dst)? == 4 => {
            let selector = crate::alu::shift_selector(name)?;
            let value = format!("shift32({}, {selector}, {})", read(dst)?, count(n)?);
            write(dst, &value)?
        }
        _ => return None,
    };
    Some(format!("{{ {body} }}"))
}

fn segment_store(reg: Reg) -> Option<String> {
    Some(format!("sregs[{}] =", operand::segment(reg)?))
}

#[cfg(test)]
mod tests {
    use crate::Image;

    fn emit(bytes: &[u8]) -> Option<String> {
        let mut code = bytes.to_vec();
        code.push(0xc3);
        let image = Image {
            code,
            cs: 0,
            ip: 0,
            relocs: Default::default(),
        };
        let plan = crate::discover::discover(&image).ok()?;
        assert_eq!(plan.code[&0].bytes, bytes);
        crate::lower::lower(&plan.code[&0])
    }

    #[test]
    fn dword_registers_memory_and_immediates() {
        for (bytes, code) in [
            (&[0x66, 0x8b, 0xd4][..], "{ set32(DX, reg32(SP)); }"),
            (&[0x66, 0x35, 0, 0, 4, 0], "logic32(reg32(AX) ^ 262144u)"),
            (
                &[0x66, 0x83, 0xc6, 0xff],
                "add32(reg32(SI), 4294967295u, 0)",
            ),
            (
                &[0x66, 0x89, 0x07],
                "SetMemL(DS, (uint16_t)(0x0000 + wregs[BX]), reg32(AX));",
            ),
            (&[0x66, 0xc1, 0xe8, 0x10], "shift32(reg32(AX), 40, 16)"),
            (&[0x66, 0x58], "set32(AX, PopLong());"),
            (&[0x66, 0x6a, 0xff], "PushLong(4294967295u);"),
            (&[0x66, 0x60], "i_pushal();"),
            (&[0x66, 0x9d], "i_popfd();"),
            (&[0x66, 0xf3, 0xa5], "str_movsd(DS, 1);"),
            (&[0xf3, 0x66, 0x26, 0xa7], "str_cmpsd(ES, 1);"),
            // An operand size prefix does not widen a byte operation.
            (&[0x66, 0xb0, 1], "SetModRMRegB(0,"),
        ] {
            let c = emit(bytes).unwrap_or_else(|| panic!("{bytes:02x?}"));
            assert!(c.contains(code), "{c}");
        }
    }

    #[test]
    fn extended_opcodes_and_segments() {
        for (bytes, code) in [
            (
                &[0x0f, 0xb6, 0xc3][..],
                "wregs[AX] = (uint16_t)(GetModRMRegB(24));",
            ),
            (&[0x66, 0x0f, 0xbf, 0xc3], "set32(AX, (int16_t)wregs[BX]);"),
            (
                &[0x0f, 0x9c, 0xc0],
                "SetModRMRegB(0, (uint8_t)((!SF != !OF)));",
            ),
            (&[0x0f, 0xa3, 0x07], "((int16_t)index >> 4) * 2"),
            (&[0x0f, 0xba, 0x2f, 0x11], "index = 1, mask"),
            (&[0x0f, 0xaf, 0xc3], "imul_word(wregs[AX], wregs[BX])"),
            (&[0x0f, 0xa9], "sregs[GS] = (uint16_t)(PopWord());"),
            (&[0x64, 0x8a, 0x07], "GetMemB(FS,"),
            (&[0x0f, 0xb5, 0x1f], "sregs[GS] = GetMemAbsW(tpc_ptr + 2);"),
        ] {
            let c = emit(bytes).unwrap_or_else(|| panic!("{bytes:02x?}"));
            assert!(c.contains(code), "{c}");
        }
    }

    #[test]
    fn unsupported_sizes_remain_visible() {
        for bytes in [
            &[0x67, 0x8b, 0x07][..], // 32-bit address
            &[0x66, 0xc5, 0x1f],     // 48-bit pointer
            &[0x66, 0xcf],           // IRETD
            &[0x0f, 0xc8],           // BSWAP is a 486 instruction
        ] {
            assert!(emit(bytes).is_none(), "{bytes:02x?}");
        }
    }
}
