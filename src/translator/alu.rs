//! Lower integer arithmetic, bit operations, shifts and rotates to C.

use crate::{operand, Insn, Op, Opcode, Reg};

fn data_width(op: &Op) -> Option<u8> {
    if crate::data_transfer::segment(op) {
        return None;
    }
    operand::width(op).filter(|w| matches!(w, 1 | 2))
}

pub(crate) fn shift_selector(name: Opcode) -> Option<u8> {
    // The shift helpers inspect only bits 3..5 of ModRM.
    Some(match name {
        Opcode::Rol => 0x00,
        Opcode::Ror => 0x08,
        Opcode::Rcl => 0x10,
        Opcode::Rcr => 0x18,
        Opcode::Shl | Opcode::Sal => 0x20,
        Opcode::Shr => 0x28,
        Opcode::Sar => 0x38,
        _ => return None,
    })
}

fn multiply(signed: bool, bits: u8) -> String {
    // MUL and IMUL define CF and OF. Leave the undefined flags alone.
    let wide = 2 * bits;
    let product = if signed {
        format!("(int{bits}_t)dest * (int{bits}_t)wregs[AX]")
    } else {
        format!("(uint{wide}_t)dest * (uint{bits}_t)wregs[AX]")
    };
    let high = if bits == 16 {
        "wregs[DX] = result >> 16;"
    } else {
        ""
    };
    let overflow = if signed {
        format!("(int{wide}_t)result != (int{bits}_t)result")
    } else {
        format!("result > UINT{bits}_MAX")
    };
    format!("uint{wide}_t result = {product}; wregs[AX] = result; {high} CF = OF = ({overflow});")
}

/// Truncate operands to the guest operation width before computing flags.
pub(crate) fn result_only(i: &Insn) -> Option<String> {
    let (dst, rest) = i.ops.split_first()?;
    let value = operand::read(dst)?;
    let expr = match (i.opcode, rest) {
        (Opcode::Inc, []) => format!("{value} + 1"),
        (Opcode::Dec, []) => format!("{value} - 1"),
        (Opcode::Neg, []) => format!("-{value}"),
        (name, [src]) => {
            let op = match name {
                Opcode::Add => "+",
                Opcode::Sub => "-",
                Opcode::And => "&",
                Opcode::Or => "|",
                Opcode::Xor => "^",
                _ => return None,
            };
            format!("{value} {op} {}", operand::read(src)?)
        }
        _ => return None,
    };
    operand::write(dst, &expr)
}

pub fn lower(i: &Insn) -> Option<String> {
    let name = i.opcode;
    if let (Opcode::Aam, [0xd4, base @ 1..=255]) = (name, i.bytes.as_slice()) {
        return Some(format!("{{ unsigned al = (uint8_t)wregs[AX]; wregs[AX] = ((al / {base}) << 8) | (al % {base}); arith_szp(al % {base}, 128); }}"));
    }
    if matches!(name, Opcode::Daa | Opcode::Das | Opcode::Aaa | Opcode::Aas) && i.ops.is_empty() {
        return Some(format!("{{ i_{name}(); }}"));
    }
    let (dst, rest) = i.ops.split_first()?;
    let width = data_width(dst)?;
    let bits = width * 8;
    let suffix = if width == 1 { "B" } else { "W" };
    let ty = format!("uint{bits}_t");
    let mut body = format!("{ty} dest = {};", operand::read(dst)?);
    match (name, rest) {
        (
            Opcode::Add
            | Opcode::Adc
            | Opcode::Sub
            | Opcode::Sbb
            | Opcode::Cmp
            | Opcode::And
            | Opcode::Or
            | Opcode::Xor
            | Opcode::Test,
            [src],
        ) => {
            if matches!((dst, src), (Op::Mem { .. }, Op::Mem { .. }))
                || (!matches!(src, Op::Imm(_)) && data_width(src)? != width)
            {
                return None;
            }
            let value = operand::read(src)?;
            let op = name.name().to_ascii_uppercase();
            body.push_str(&format!(" {ty} src = ({ty})({value}); {op}_{bits}();"));
            if matches!(name, Opcode::Cmp | Opcode::Test) {
                return Some(format!("{{ {body} }}"));
            }
        }
        (Opcode::Inc | Opcode::Dec | Opcode::Neg, []) => {
            // INC/DEC preserve CF. Bit 4 records the low nibble carry.
            let sign = 1u16 << (bits - 1);
            let (expr, overflow) = match name {
                Opcode::Inc => ("dest + 1", sign),
                Opcode::Dec => ("dest - 1", sign - 1),
                _ => ("-dest", sign),
            };
            body.push_str(&format!(
                " {ty} old = dest; dest = {expr}; OF = (dest == {overflow}); \
                 AF = (old ^ dest) & 0x10; SetZF{suffix}(dest); SetSF{suffix}(dest); SetPF(dest);"
            ));
            if name == Opcode::Neg {
                body.push_str(" CF = (dest != 0);");
            }
        }
        (Opcode::Not, []) => body.push_str(" dest = ~dest;"),
        (Opcode::Mul | Opcode::Imul, []) => {
            let product = multiply(name == Opcode::Imul, bits);
            return Some(format!("{{ {body} {product} }}"));
        }
        (Opcode::Imul, [src, Op::Imm(mult @ -32768..=65535)])
            if matches!(dst, Op::Reg(_)) && width == 2 =>
        {
            if data_width(src)? != 2 {
                return None;
            }
            let value = operand::read(src)?;
            body =
                format!("uint16_t dest, src = {value}; int16_t mult = (int16_t)({mult}); IMUL_2;");
        }
        (_, [count]) => {
            let selector = shift_selector(name)?;
            let count = match count {
                Op::Imm(n @ 0..=255) => n.to_string(),
                Op::Reg(reg) if *reg == Reg::CL => operand::read(count)?,
                _ => return None,
            };
            let size = suffix.to_ascii_lowercase();
            body.push_str(&format!(
                " dest = shifts_{size}(dest, {selector}, {count});"
            ));
        }
        // DIV/IDIV can trap and invalidate the rest of the translated block.
        _ => return None,
    }
    let write = operand::write(dst, "dest")?;
    Some(format!("{{ {body} {write} }}"))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn reg(name: Reg) -> Op {
        Op::Reg(name)
    }

    fn emit(name: Opcode, ops: Vec<Op>) -> Option<String> {
        lower(&Insn {
            at: 0,
            bytes: vec![],
            opcode: name,
            prefixes: Default::default(),
            ops,
            targets: vec![],
            fallthrough: true,
            control: false,
        })
    }

    #[test]
    fn typed_macros_and_writeback() {
        for (dst, bits) in [(reg(Reg::AH), 8), (reg(Reg::BX), 16)] {
            let write = operand::write(&dst, "dest").unwrap();
            for name in [
                Opcode::Add,
                Opcode::Adc,
                Opcode::Sub,
                Opcode::Sbb,
                Opcode::And,
                Opcode::Or,
                Opcode::Xor,
                Opcode::Cmp,
                Opcode::Test,
            ] {
                let c = emit(name, vec![dst.clone(), Op::Imm(-1)]).unwrap();
                assert!(c.contains(&format!("uint{bits}_t src")));
                assert!(c.contains(&format!("{}_{bits}();", name.name().to_ascii_uppercase())));
                assert_eq!(
                    c.contains(&write),
                    !matches!(name, Opcode::Cmp | Opcode::Test)
                );
            }
        }
    }

    #[test]
    fn carry_and_shift_forms() {
        for name in [Opcode::Inc, Opcode::Dec, Opcode::Not] {
            assert!(!emit(name, vec![reg(Reg::AX)]).unwrap().contains("CF"));
        }
        assert!(emit(Opcode::Neg, vec![reg(Reg::AL)])
            .unwrap()
            .contains("CF ="));
        assert!(emit(Opcode::Rcr, vec![reg(Reg::CL), reg(Reg::CL)])
            .unwrap()
            .contains("shifts_b(dest, 24,"));
        assert!(emit(Opcode::Sar, vec![reg(Reg::BX), Op::Imm(0)])
            .unwrap()
            .contains("shifts_w(dest, 56, 0)"));
    }

    #[test]
    fn implicit_and_explicit_products() {
        let byte = emit(Opcode::Mul, vec![reg(Reg::AH)]).unwrap();
        assert!(byte.contains("wregs[AX] = result"));
        assert!(!byte.contains("wregs[DX]"));
        let word = emit(Opcode::Imul, vec![reg(Reg::DX)]).unwrap();
        assert!(word.contains("wregs[DX] = result >> 16"));
        let immediate = emit(Opcode::Imul, vec![reg(Reg::BX), reg(Reg::AX), Op::Imm(-2)]).unwrap();
        assert!(immediate.contains("IMUL_2;"));
        assert!(immediate.contains(&operand::write(&reg(Reg::BX), "dest").unwrap()));
    }

    #[test]
    fn defer_unsupported_forms() {
        assert!(emit(Opcode::Add, vec![reg(Reg::AX), reg(Reg::BL)]).is_none());
        assert!(emit(Opcode::Inc, vec![reg(Reg::DS)]).is_none());
        assert!(emit(Opcode::Shl, vec![reg(Reg::AL), reg(Reg::DL)]).is_none());
        assert!(emit(Opcode::Imul, vec![reg(Reg::AX), reg(Reg::BX)]).is_none());
        assert!(emit(Opcode::Idiv, vec![reg(Reg::BX)]).is_none());
    }
}
