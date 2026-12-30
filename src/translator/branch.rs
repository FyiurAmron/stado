//! Near control transfers. The dispatcher has already advanced the 16-bit IP.

use crate::{operand, Insn, Op, Opcode};

/// Conditions in encoding order, shared by Jcc and SETcc.
pub fn condition_code(byte: u8) -> &'static str {
    use Opcode::*;
    let order = [
        Jo, Jno, Jb, Jae, Je, Jne, Jbe, Ja, Js, Jns, Jp, Jnp, Jl, Jge, Jle, Jg,
    ];
    condition(order[usize::from(byte & 15)]).unwrap()
}

pub(crate) fn condition(opcode: Opcode) -> Option<&'static str> {
    Some(match opcode {
        Opcode::Jo => "OF",
        Opcode::Jno => "!OF",
        Opcode::Jb => "CF",
        Opcode::Jae => "!CF",
        Opcode::Je => "ZF",
        Opcode::Jne => "!ZF",
        Opcode::Jbe => "CF || ZF",
        Opcode::Ja => "!CF && !ZF",
        Opcode::Js => "SF",
        Opcode::Jns => "!SF",
        Opcode::Jp => "PF",
        Opcode::Jnp => "!PF",
        // Compare truth values: some flag producers store bit masks.
        Opcode::Jl => "!SF != !OF",
        Opcode::Jge => "!SF == !OF",
        Opcode::Jle => "(!SF != !OF) || ZF",
        Opcode::Jg => "(!SF == !OF) && !ZF",
        Opcode::Jcxz => "!wregs[CX]",
        // Decrement even when ZF alone rules out the branch.
        Opcode::Loop => "--wregs[CX]",
        Opcode::Loope => "--wregs[CX] && ZF",
        Opcode::Loopne => "--wregs[CX] && !ZF",
        _ => return None,
    })
}

pub fn lower(i: &Insn) -> Option<String> {
    let body = match (i.opcode, i.ops.as_slice()) {
        (Opcode::Ret, []) => "ip = PopWord();".to_owned(),
        (Opcode::Ret, [Op::Imm(n)]) => {
            let count = u16::try_from(*n).ok()?;
            format!("ip = PopWord(); wregs[SP] += {count};")
        }
        (Opcode::Call | Opcode::Jmp, [Op::Imm(d)]) => {
            let disp = i16::try_from(*d).ok()?;
            let push = if i.opcode == Opcode::Call {
                "PushWord(ip); "
            } else {
                ""
            };
            format!("{push}ip += {disp};")
        }
        (Opcode::Call | Opcode::Jmp, [op]) if operand::width(op) == Some(2) => {
            let target = operand::read(op)?;
            if i.opcode == Opcode::Call {
                // SP or memory at SS:SP-2 may supply the destination.
                format!("uint16_t dest = {target}; PushWord(ip); ip = dest;")
            } else {
                format!("ip = {target};")
            }
        }
        (name, [Op::Imm(d)]) if name.conditional() => {
            let cond = condition(name)?;
            let disp = match i.bytes.as_slice() {
                [.., 0x0f, 0x80..=0x8f, _, _] => i16::try_from(*d).ok()?,
                [.., 0x70..=0x7f | 0xe0..=0xe3, _] => i16::from(i8::try_from(*d).ok()?),
                _ => return None,
            };
            format!("if ({cond}) ip += {disp};")
        }
        _ => return None,
    };
    Some(format!("{{ {body} }}"))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::Reg;

    fn branch(name: Opcode, bytes: &[u8], ops: Vec<Op>) -> Option<String> {
        lower(&Insn {
            at: 0,
            bytes: bytes.to_vec(),
            opcode: name,
            prefixes: Default::default(),
            ops,
            targets: vec![],
            fallthrough: false,
            control: true,
        })
    }

    #[test]
    fn short_conditions_use_the_required_flags() {
        for (name, opcode, cond) in [
            (Opcode::Jl, 0x7c, "!SF != !OF"),
            (Opcode::Jge, 0x7d, "!SF == !OF"),
            (Opcode::Jle, 0x7e, "(!SF != !OF) || ZF"),
            (Opcode::Jg, 0x7f, "(!SF == !OF) && !ZF"),
            (Opcode::Loopne, 0xe0, "--wregs[CX] && !ZF"),
            (Opcode::Loope, 0xe1, "--wregs[CX] && ZF"),
            (Opcode::Loop, 0xe2, "--wregs[CX]"),
            (Opcode::Jcxz, 0xe3, "!wregs[CX]"),
        ] {
            assert_eq!(
                branch(name, &[opcode, 0x80], vec![Op::Imm(-128)]).unwrap(),
                format!("{{ if ({cond}) ip += -128; }}")
            );
        }
    }

    #[test]
    fn near_conditions_use_signed_word_displacements() {
        for (opcode, cond) in [(Opcode::Je, 0x84), (Opcode::Jl, 0x8c), (Opcode::Jge, 0x8d)] {
            for d in [i16::MIN, -129, 128, i16::MAX] {
                let [lo, hi] = d.to_le_bytes();
                let code = branch(opcode, &[0x0f, cond, lo, hi], vec![Op::Imm(d.into())]).unwrap();
                assert_eq!(
                    code,
                    format!("{{ if ({}) ip += {d}; }}", condition(opcode).unwrap())
                );
            }
        }
    }

    #[test]
    fn call_and_return_order() {
        assert_eq!(
            branch(Opcode::Call, &[0xe8, 0, 0x80], vec![Op::Imm(-32768)]).unwrap(),
            "{ PushWord(ip); ip += -32768; }"
        );
        let sp = Op::Reg(Reg::SP);
        let call = branch(Opcode::Call, &[0xff, 0xd4], vec![sp.clone()]).unwrap();
        let read = operand::read(&sp).unwrap();
        assert_eq!(
            call,
            format!("{{ uint16_t dest = {read}; PushWord(ip); ip = dest; }}")
        );
        assert_eq!(
            branch(Opcode::Ret, &[0xc2, 6, 0], vec![Op::Imm(6)]).unwrap(),
            "{ ip = PopWord(); wregs[SP] += 6; }"
        );
        assert!(branch(Opcode::Retf, &[0xcb], vec![]).is_none());
        assert!(branch(Opcode::Call, &[0x9a, 0, 0, 0, 0], vec![Op::Imm(0); 2]).is_none());
    }
}
