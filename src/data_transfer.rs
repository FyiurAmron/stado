//! Data transfers, stack operations and flag manipulation.

use crate::operand::{address, read, width, write};
use crate::{Insn, Op, Opcode, Reg};

pub(crate) fn segment(op: &Op) -> bool {
    matches!(op, Op::Reg(r) if crate::operand::segment(*r).is_some())
}

fn writable(op: &Op) -> bool {
    !matches!(op, Op::Imm(_)) && !matches!(op, Op::Reg(r) if *r == Reg::CS)
}

fn exchange(a: &Op, b: &Op) -> Option<String> {
    // Store memory before changing any register used in its address.
    let (dst, reg) = match (a, b) {
        (_, Op::Reg(_)) => (a, b),
        (Op::Reg(_), _) => (b, a),
        _ => return None,
    };
    if segment(dst) || segment(reg) || width(dst)? != width(reg)? {
        return None;
    }
    let saved = read(dst)?;
    let first = write(dst, &read(reg)?)?;
    let second = write(reg, "tpc_saved")?;
    Some(format!("uint16_t tpc_saved = {saved}; {first} {second}"))
}

fn far_load(dst: &Op, src: &Op, target: &str) -> Option<String> {
    let Op::Mem {
        seg, width: 2 | 4, ..
    } = src
    else {
        return None;
    };
    // Both words belong to one memory operand. Capture the physical
    // address before replacing a segment or base register.
    let seg = crate::operand::segment(*seg)?;
    let off = address(src)?;
    let store = write(dst, "GetMemAbsW(tpc_ptr)")?;
    Some(format!(
        "uint32_t tpc_ptr = sregs[{seg}] * 16u + {off}; \
         {store} sregs[{target}] = GetMemAbsW(tpc_ptr + 2);"
    ))
}

pub fn lower(i: &Insn) -> Option<String> {
    let body = match (i.opcode, i.ops.as_slice()) {
        (Opcode::Mov, [dst, src]) if writable(dst) => {
            let size = width(dst)?;
            if matches!((dst, src), (Op::Mem { .. }, Op::Mem { .. }))
                || (segment(dst) && (segment(src) || matches!(src, Op::Imm(_))))
                || (!matches!(src, Op::Imm(_)) && width(src)? != size)
            {
                return None;
            }
            write(dst, &read(src)?)?
        }
        (Opcode::Xchg, [a, b]) => exchange(a, b)?,
        (
            name @ (Opcode::Lea
            | Opcode::Lds
            | Opcode::Les
            | Opcode::Lfs
            | Opcode::Lgs
            | Opcode::Lss),
            [dst @ Op::Reg(_), src @ Op::Mem { .. }],
        ) if width(dst)? == 2 && !segment(dst) => match name {
            Opcode::Lea => write(dst, &address(src)?)?,
            Opcode::Lds => far_load(dst, src, "DS")?,
            Opcode::Lfs => far_load(dst, src, "FS")?,
            Opcode::Lgs => far_load(dst, src, "GS")?,
            Opcode::Lss => far_load(dst, src, "SS")?,
            _ => far_load(dst, src, "ES")?,
        },
        // On 286 and later, PUSH SP saves SP before the decrement.
        (Opcode::Push, [src]) if matches!(src, Op::Imm(_)) || width(src)? == 2 => {
            format!("PushWord({});", read(src)?)
        }
        (Opcode::Pop, [dst]) if writable(dst) && width(dst)? == 2 => write(dst, "PopWord()")?,
        (Opcode::Pushaw, []) => "i_pusha();".into(),
        (Opcode::Popaw, []) => "i_popa();".into(),
        (Opcode::Enter, [Op::Imm(size), Op::Imm(0)]) => format!(
            "PushWord(wregs[BP]); wregs[BP] = wregs[SP]; wregs[SP] -= {};",
            *size as u16
        ),
        (Opcode::Leave, []) => "i_leave();".into(),
        (Opcode::Pushf, []) => "PushWord(CompressFlags());".into(),
        // Keep flag restoration at the end of a basic block.
        (Opcode::Popf, []) if i.control => "do_popf();".into(),
        (Opcode::Lahf, []) => "i_lahf();".into(),
        (Opcode::Sahf, []) => "i_sahf();".into(),
        (Opcode::Clc, []) => "CF = 0;".into(),
        (Opcode::Stc, []) => "CF = 1;".into(),
        (Opcode::Cmc, []) => "CF = !CF;".into(),
        (Opcode::Cld, []) => "DF = 0;".into(),
        (Opcode::Std, []) => "DF = 1;".into(),
        (Opcode::Cli, []) => "IF = 0;".into(),
        (Opcode::Sti, []) => "i_sti();".into(),
        (Opcode::Cbw, []) => "wregs[AX] = (int8_t)wregs[AX];".into(),
        (Opcode::Cwd, []) => "wregs[DX] = (wregs[AX] & 0x8000) ? 0xffff : 0;".into(),
        // Only bare opcodes: the helpers use implicit DS and advance once.
        (Opcode::Xlatb, _) if i.prefixes == crate::Prefixes::default() => "i_xlat();".into(),
        (
            op @ (Opcode::Movsb
            | Opcode::Movsw
            | Opcode::Stosb
            | Opcode::Stosw
            | Opcode::Lodsb
            | Opcode::Lodsw),
            _,
        ) if i.prefixes == crate::Prefixes::default() => format!("i_{op}();"),
        (Opcode::Nop, []) if i.bytes == [0x90] => String::new(),
        _ => return None,
    };
    Some(format!("{{ {body} }}"))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn insn(bytes: &[u8], opcode: Opcode, ops: Vec<Op>) -> Insn {
        Insn {
            at: 0,
            bytes: bytes.to_vec(),
            opcode,
            prefixes: Default::default(),
            ops,
            targets: vec![],
            fallthrough: true,
            control: false,
        }
    }

    fn reg(name: Reg) -> Op {
        Op::Reg(name)
    }

    fn indirect(width: u8) -> Op {
        Op::Mem {
            seg: Reg::DS,
            base: Reg::BX,
            index: Reg::Absent,
            disp: 0,
            width,
        }
    }

    #[test]
    fn exchange_preserves_address_register_until_store() {
        let mut i = insn(&[0x87, 0x1f], Opcode::Xchg, vec![indirect(2), reg(Reg::BX)]);
        let code = lower(&i).unwrap();
        let store = write(&indirect(2), &read(&reg(Reg::BX)).unwrap()).unwrap();
        let update = write(&reg(Reg::BX), "tpc_saved").unwrap();
        assert!(code.find(&store).unwrap() < code.find(&update).unwrap());
        i.ops.reverse();
        assert_eq!(lower(&i).unwrap(), code);
    }

    #[test]
    fn far_load_uses_original_physical_address() {
        let i = insn(&[0xc5, 0x1f], Opcode::Lds, vec![reg(Reg::BX), indirect(4)]);
        let code = lower(&i).unwrap();
        assert!(code.contains("sregs[DS] * 16u"));
        assert!(code.contains("sregs[DS] = GetMemAbsW(tpc_ptr + 2);"));
    }

    #[test]
    fn stack_and_trap_boundaries() {
        let mut i = insn(&[0x9d], Opcode::Popf, vec![]);
        assert!(lower(&i).is_none());
        i.control = true;
        assert_eq!(lower(&i).unwrap(), "{ do_popf(); }");
        assert!(lower(&insn(&[0x54], Opcode::Push, vec![reg(Reg::SP)])).is_some());
        assert!(lower(&insn(&[0x5c], Opcode::Pop, vec![reg(Reg::SP)])).is_some());
        assert!(lower(&insn(&[0x0f], Opcode::Pop, vec![reg(Reg::CS)])).is_none());
    }

    #[test]
    fn declines_unsafe_forms() {
        assert!(lower(&insn(
            &[0x8e, 0xc8],
            Opcode::Mov,
            vec![reg(Reg::CS), reg(Reg::AX)]
        ))
        .is_none());
        let mut lods = insn(&[0x26, 0xac], Opcode::Lodsb, vec![]);
        lods.prefixes.segment = Reg::ES;
        assert!(lower(&lods).is_none());
        assert!(lower(&insn(&[0x66, 0x98], Opcode::Cwde, vec![])).is_none());
        assert!(lower(&insn(&[0x98], Opcode::Cbw, vec![])).is_some());
    }
}
