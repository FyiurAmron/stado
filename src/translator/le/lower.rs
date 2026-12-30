//! Lower flat-address instructions. Only the integer operations with the
//! same semantics in both modes go through the real-mode lowerers.
use crate::{branch, i386, operand, Insn, Op, Opcode, Reg, Repeat, Size};
use capstone::arch::x86::X86Insn::{X86_INS_LSL, X86_INS_VERR};

pub(super) fn condition(i: &Insn) -> Option<&'static str> {
    Some(match i.opcode {
        Opcode::Jecxz => "!reg32(CX)",
        Opcode::Loop => "pm_loop()",
        Opcode::Loope => "pm_loop() && ZF",
        Opcode::Loopne => "pm_loop() && !ZF",
        name => branch::condition(name)?,
    })
}

fn string(i: &Insn) -> Option<String> {
    use Opcode::*;
    let width = match i.opcode {
        Movsb | Stosb | Lodsb | Cmpsb | Scasb => 1,
        Movsw | Stosw | Lodsw | Cmpsw | Scasw => 2,
        Movsd | Stosd | Lodsd | Cmpsd | Scasd => 4,
        _ => return None,
    };
    let seg = match i.prefixes.segment {
        Reg::Absent => "DS",
        r => operand::segment(r)?,
    };
    let reg = Op::Reg(match width {
        1 => Reg::AL,
        2 => Reg::AX,
        _ => Reg::EAX,
    });
    let read = format!("pm_read({seg}, reg32(SI), {width})");
    let mut body = match i.opcode {
        Movsb | Movsw | Movsd => format!("pm_write(ES, reg32(DI), {width}, {read});"),
        Stosb | Stosw | Stosd => {
            format!("pm_write(ES, reg32(DI), {width}, {});", i386::read(&reg)?)
        }
        Lodsb | Lodsw | Lodsd => i386::write(&reg, &read)?,
        _ => {
            let a = if matches!(i.opcode, Scasb | Scasw | Scasd) {
                i386::read(&reg)?
            } else {
                read
            };
            let b = format!("pm_read(ES, reg32(DI), {width})");
            if width == 4 {
                format!("sub32({a}, {b}, 0);")
            } else {
                format!("arith_sub({a}, {b}, 0, {}u);", 1 << (width * 8 - 1))
            }
        }
    };
    if !matches!(i.opcode, Stosb | Stosw | Stosd | Scasb | Scasw | Scasd) {
        body += &format!(" set32(SI, reg32(SI) + (DF ? -{width} : {width}));");
    }
    if !matches!(i.opcode, Lodsb | Lodsw | Lodsd) {
        body += &format!(" set32(DI, reg32(DI) + (DF ? -{width} : {width}));");
    }
    if i.prefixes.repeat == Repeat::None {
        return Some(body);
    }
    let stop = match i.prefixes.repeat {
        Repeat::Repe => " if (!ZF) break;",
        Repeat::Repne if i.opcode.compares() => " if (ZF) break;",
        _ => "",
    };
    Some(format!(
        "while (reg32(CX)) {{ {body} set32(CX, reg32(CX) - 1);{stop} }}"
    ))
}

fn store(dst: &Op, value: &str) -> Option<String> {
    if let Op::Reg(r) = dst {
        if let Some(seg) = operand::segment(*r) {
            return (*r != Reg::CS).then(|| format!("pm_setseg({seg}, {value});"));
        }
    }
    i386::write(dst, value)
}

pub(super) fn lower(i: &Insn) -> Option<String> {
    use Opcode::*;
    if i.prefixes.address != Size::Dword || i.prefixes.lock {
        return None;
    }
    if i.opcode.is_string() {
        return string(i);
    }
    if i.prefixes.repeat != Repeat::None {
        return None;
    }
    let long = i.prefixes.operand == Size::Dword;
    let width = if long { 4 } else { 2 };
    let next = i.at + i.bytes.len();
    Some(match (i.opcode, i.ops.as_slice()) {
        (Call, [Op::Imm(_)]) if long => format!("pm_push({next}u, 4);"),
        (Jmp, [Op::Imm(_)]) if long => String::new(),
        (name, [Op::Imm(_)]) if name.conditional() && long => {
            condition(i)?;
            String::new()
        }
        (Ret, [] | [Op::Imm(_)]) if long => {
            let pop = match i.ops.first() {
                Some(Op::Imm(n)) => u16::try_from(*n).ok()?,
                _ => 0,
            };
            format!("pm_eip = pm_pop(4); set32(SP, reg32(SP) + {pop}u);")
        }
        (Int, [Op::Imm(n @ (0x10 | 0x1a | 0x21 | 0x31 | 0x33))]) => format!("pm_interrupt({n});"),
        (Push, [src]) => format!("pm_push({}, {width});", i386::read(src)?),
        (Pop, [dst]) => {
            // POP [ESP+...] addresses memory after the stack increment.
            format!(
                "uint32_t popped = pm_pop({width}); {}",
                store(dst, "popped")?
            )
        }
        (Pushal | Pushaw, []) => format!("pm_pusha({width});"),
        (Popal | Popaw, []) => format!("pm_popa({width});"),
        (Pushfd | Pushf, []) => format!("pm_push(CompressFlags(), {width});"),
        (Popfd | Popf, []) => format!("ExpandFlags(pm_pop({width}));"),
        (Leave, []) if long => "set32(SP, reg32(BP)); set32(BP, pm_pop(4));".into(),
        (Enter, [Op::Imm(n), Op::Imm(0)]) if long => format!(
            "pm_push(reg32(BP), 4); set32(BP, reg32(SP)); set32(SP, reg32(SP) - {}u);",
            u16::try_from(*n).ok()?
        ),
        (Mov, [dst, src]) => store(dst, &i386::read(src)?)?,
        (Lea, [dst, src]) => i386::write(dst, &operand::address(src)?)?,
        (name @ (Les | Lds | Lss | Lfs | Lgs), [dst, src @ Op::Mem32 { seg, .. }]) if long => {
            let seg = operand::segment(*seg)?;
            let at = operand::address(src)?;
            let write = i386::write(dst, "value")?;
            let dest = match name {
                Les => "ES",
                Lds => "DS",
                Lss => "SS",
                Lfs => "FS",
                _ => "GS",
            };
            format!("uint32_t value = pm_far_load({dest}, {seg}, {at}); {write}")
        }
        (Other(X86_INS_VERR), [src]) => {
            format!(
                "uint32_t limit; ZF = pm_limit({}, &limit);",
                i386::read(src)?
            )
        }
        (Other(X86_INS_LSL), [dst, src]) => {
            let write = i386::write(dst, "limit")?;
            format!(
                "uint32_t limit; ZF = pm_limit({}, &limit); if (ZF) {{ {write} }}",
                i386::read(src)?
            )
        }
        (Cdq, []) => "set32(DX, -(reg32(AX) >> 31));".into(),
        (Cwde, []) => "set32(AX, (int16_t)wregs[AX]);".into(),
        (Nop, _) => String::new(),
        (Cbw | Cwd | Clc | Cmc | Stc | Cli | Sti | Cld | Std | Lahf | Sahf | Xchg, _) => {
            crate::data_transfer::lower(i).or_else(|| i386::lower(i))?
        }
        (Bt | Bts | Btr | Btc, [Op::Mem32 { .. }, Op::Reg(_)]) => return None,
        (
            Add | Adc | Sub | Sbb | And | Or | Xor | Cmp | Test | Neg | Not | Inc | Dec | Shl | Sal
            | Shr | Sar | Shld | Shrd | Rcl | Rcr | Rol | Ror | Mul | Imul | Movzx | Movsx | Setcc
            | Bt | Bts | Btr | Btc | Bsf | Bsr,
            _,
        ) => crate::alu::lower(i).or_else(|| i386::lower(i))?,
        (Div | Idiv, [src]) => {
            let value = i386::read(src)?;
            match operand::width(src) {
                Some(1) => format!("i_{}b({value});", i.opcode),
                Some(2) => format!("i_{}w({value});", i.opcode),
                _ => i386::lower(i)?,
            }
        }
        (In | Out, _) => {
            let mut port = i.clone();
            port.prefixes.operand = Size::Word;
            port.prefixes.address = Size::Word;
            crate::lower::lower(&port)?
        }
        _ => return None,
    })
}
