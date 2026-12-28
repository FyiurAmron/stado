//! Lower x87 to host x87. Everything except the operand address comes from the
//! raw encoding: assemblers and disassemblers disagree on the names of the
//! reversed and popping forms, but the opcode itself is unambiguous.
use crate::operand::{address, segment};
use crate::{Insn, Op, Opcode};

/// ESC byte, ModR/M byte and length of the equivalent x87 instruction. The
/// interrupt forms used by Borland emulators are one byte longer.
fn escape(i: &Insn) -> Option<(u8, u8, usize)> {
    let len = i.bytes.len();
    match i.bytes[..] {
        [0xcd, n @ 0x34..=0x3b, modrm, ..] => return Some((n + 0xa4, modrm, len - 1)),
        [0xcd, 0x3c, esc, modrm, ..] => return Some((esc | 0xc0, modrm, len - 1)),
        _ => {}
    }
    let prefixes = i
        .bytes
        .iter()
        .take_while(|b| {
            matches!(
                b,
                0x26 | 0x2e | 0x36 | 0x3e | 0x64..=0x67 | 0xf0 | 0xf2 | 0xf3
            )
        })
        .count();
    match i.bytes[prefixes..] {
        [esc @ 0xd8..=0xdf, modrm, ..] => Some((esc, modrm, len)),
        _ => None,
    }
}

/// Startup code probes for a coprocessor with FNINIT, FNSTCW and WAIT even in
/// programs that never use one. Any other instruction needs a working x87.
pub fn required(i: &Insn) -> bool {
    i.opcode == Opcode::Fshortcut
        || (escape(i).is_some() && !matches!(i.opcode, Opcode::Fninit | Opcode::Fnstcw))
}

/// The instruction writes its memory operand.
pub fn stores(i: &Insn) -> bool {
    escape(i).is_some_and(|(esc, modrm, _)| {
        modrm < 0xc0
            && matches!(
                (esc, modrm >> 3 & 7),
                (0xd9 | 0xdd, 2 | 3 | 6 | 7) | (0xdb, 2 | 3 | 7) | (0xdf, 2 | 3 | 6 | 7)
            )
    })
}

fn begin(esc: u8, modrm: u8, len: usize) -> String {
    let opcode = u16::from(esc & 7) << 8 | u16::from(modrm);
    format!("fpu_begin({opcode:#05x}, {len});")
}

// Accept 8087 to 80387 encodings only. Reserved forms and later additions
// such as FCMOV, FCOMI and FISTTP are invalid on the machines we translate for.
fn register(esc: u8, modrm: u8, len: usize) -> Option<String> {
    Some(match (esc, modrm) {
        // FENI, FDISI and FSETPM have no effect on the 387.
        (0xdb, 0xe0 | 0xe1 | 0xe4) => "/* ignored by the 387 */".into(),
        (0xdb, 0xe2) => "fpu_fnclex();".into(),
        (0xdb, 0xe3) => "fpu_fninit();".into(),
        (0xdf, 0xe0) => "wregs[AX] = fpu_fnstsw();".into(),
        (0xd8, _)
        | (0xd9, 0xc0..=0xd0 | 0xe0 | 0xe1 | 0xe4 | 0xe5 | 0xe8..=0xee | 0xf0..=0xff)
        | (0xda, 0xe9)
        | (0xdc, 0xc0..=0xcf | 0xe0..=0xff)
        | (0xdd, 0xc0..=0xc7 | 0xd0..=0xef)
        | (0xde, 0xc0..=0xcf | 0xd9 | 0xe0..=0xff)
        | (0xdf, 0xc0..=0xc7) => {
            format!(
                "{} FPU_HOST({esc:#04x}, {modrm:#04x});",
                begin(esc, modrm, len)
            )
        }
        _ => return None,
    })
}

fn memory(esc: u8, modrm: u8, len: usize, op: &Op) -> Option<String> {
    let Op::Mem { seg, .. } = op else { return None };
    let at = format!("{}, {}", segment(*seg)?, address(op)?);
    let reg = modrm >> 3 & 7;
    let (store, size) = match (esc, reg) {
        (0xd9, 4) => return Some(format!("fpu_wait(); fpu_fldenv({at});")),
        (0xd9, 5) => return Some(format!("fpu_wait(); fpu_fldcw(GetMemW({at}));")),
        (0xd9, 6) => return Some(format!("fpu_fnstenv({at});")),
        (0xd9, 7) => return Some(format!("SetMemW({at}, fpu_fnstcw());")),
        (0xdd, 4) => return Some(format!("fpu_wait(); fpu_frstor({at});")),
        (0xdd, 6) => return Some(format!("fpu_fnsave({at});")),
        (0xdd, 7) => return Some(format!("SetMemW({at}, fpu_fnstsw());")),
        (0xd8 | 0xda, _) | (0xd9 | 0xdb, 0) => (false, 4),
        (0xdc, _) | (0xdd, 0) | (0xdf, 5) => (false, 8),
        (0xde, _) | (0xdf, 0) => (false, 2),
        (0xdb, 5) | (0xdf, 4) => (false, 10),
        (0xd9 | 0xdb, 2 | 3) => (true, 4),
        (0xdd, 2 | 3) | (0xdf, 7) => (true, 8),
        (0xdf, 2 | 3) => (true, 2),
        (0xdb, 7) | (0xdf, 6) => (true, 10),
        _ => return None,
    };
    let begin = begin(esc, modrm, len);
    let host = format!("FPU_HOST({esc:#04x}, {:#04x});", reg << 3);
    Some(if store {
        format!("{begin} {host} fpu_store({at}, {size});")
    } else {
        format!("{begin} fpu_load({at}, {size}); {host}")
    })
}

pub fn lower(i: &Insn) -> Option<String> {
    let body = match (i.opcode, i.ops.as_slice()) {
        (Opcode::Wait, []) => "fpu_wait();".into(),
        // Functions below ECh are absent from the handler we have verified.
        (Opcode::Fshortcut, [Op::Imm(n @ 0xec..=0xfe)]) if n % 2 == 0 => {
            format!("fpu_shortcut({n:#x});")
        }
        _ => {
            let (esc, modrm, len) = escape(i)?;
            if modrm >= 0xc0 {
                register(esc, modrm, len)?
            } else {
                let op = i.ops.iter().find(|op| matches!(op, Op::Mem { .. }))?;
                memory(esc, modrm, len, op)?
            }
        }
    };
    Some(format!("{{ {body} }}"))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{lower, reloc, Image, Reg};

    fn decode(bytes: &[u8]) -> (Image, Insn) {
        let mut code = bytes.to_vec();
        code.push(0xc3);
        let image = Image {
            code,
            cs: 0,
            ip: 0,
            relocs: Default::default(),
        };
        let plan = crate::discover::discover(&image).unwrap();
        (image, plan.code[&0].clone())
    }

    fn emit(bytes: &[u8]) -> Option<String> {
        lower::lower_image(&decode(bytes).1, true)
    }

    #[test]
    fn reversed_and_popping_forms_keep_their_encoding() {
        for (bytes, host) in [
            ([0xd8, 0xe1], "fpu_begin(0x0e1, 2); FPU_HOST(0xd8, 0xe1);"), // FSUB ST,ST(1)
            ([0xdc, 0xe9], "fpu_begin(0x4e9, 2); FPU_HOST(0xdc, 0xe9);"), // FSUB ST(1),ST
            ([0xde, 0xe1], "fpu_begin(0x6e1, 2); FPU_HOST(0xde, 0xe1);"), // FSUBRP
            ([0xde, 0xf9], "fpu_begin(0x6f9, 2); FPU_HOST(0xde, 0xf9);"), // FDIVP
        ] {
            assert_eq!(emit(&bytes).unwrap(), format!("{{ {host} }}"));
            // The interrupt form differs only in its length.
            assert_eq!(
                emit(&[0xcd, bytes[0] - 0xa4, bytes[1]]).unwrap(),
                format!("{{ {host} }}")
            );
        }
    }

    #[test]
    fn memory_operands_have_fixed_sizes() {
        for (bytes, code) in [
            (
                &[0xd8, 0x37][..],
                "fpu_load(DS, OFF, 4); FPU_HOST(0xd8, 0x30);",
            ),
            (&[0xdd, 0x07], "fpu_load(DS, OFF, 8); FPU_HOST(0xdd, 0x00);"),
            (
                &[0xdb, 0x2f],
                "fpu_load(DS, OFF, 10); FPU_HOST(0xdb, 0x28);",
            ),
            (
                &[0xdf, 0x37],
                "FPU_HOST(0xdf, 0x30); fpu_store(DS, OFF, 10);",
            ),
            (
                &[0x26, 0xdf, 0x1f],
                "FPU_HOST(0xdf, 0x18); fpu_store(ES, OFF, 2);",
            ),
            (
                &[0xcd, 0x3c, 0x5f, 0x3f],
                "FPU_HOST(0xdf, 0x38); fpu_store(SS, OFF, 8);",
            ),
            (&[0xd9, 0x2f], "fpu_wait(); fpu_fldcw(GetMemW(DS, OFF));"),
            (&[0xd9, 0x37], "fpu_fnstenv(DS, OFF);"),
            (&[0xdd, 0x27], "fpu_wait(); fpu_frstor(DS, OFF);"),
            (&[0xdd, 0x3f], "SetMemW(DS, OFF, fpu_fnstsw());"),
        ] {
            let code = code.replace("OFF", "(uint16_t)(0x0000 + wregs[BX])");
            assert!(emit(bytes).unwrap().contains(&code), "{bytes:x?}");
        }
    }

    #[test]
    fn later_and_unverified_operations_are_unsupported() {
        for bytes in [
            &[0xda, 0xc1][..],         // FCMOVB
            &[0xdb, 0xf1],             // FCOMI
            &[0xdf, 0xe9],             // FUCOMIP
            &[0xdd, 0x0f],             // FISTTP
            &[0x66, 0xd9, 0x37],       // 32-bit environment
            &[0xcd, 0x3e, 0xe4, 0x90], // compare function
            &[0xcd, 0x3e, 0xed, 0x90],
        ] {
            assert!(emit(bytes).is_none(), "{bytes:x?}");
        }
        assert!(emit(&[0xcd, 0x3e, 0xfa, 0x90])
            .unwrap()
            .contains("fpu_shortcut(0xfa);"));
    }

    #[test]
    fn only_arithmetic_attaches_a_coprocessor() {
        let probe = [0xdb, 0xe3, 0xd9, 0x3e, 0, 1, 0x9b];
        let plan = |bytes: &[u8]| crate::discover::discover(&decode(bytes).0).unwrap();
        assert!(!plan(&probe).x87);
        for insn in [&[0xd9, 0xe8][..], &[0xcd, 0x35, 0xe8], &[0xdf, 0xe0]] {
            let (image, _) = decode(&[&probe[..], insn].concat());
            let mut plan = crate::discover::discover(&image).unwrap();
            assert!(plan.x87);
            crate::verify::verify(&image, &plan).unwrap();
            plan.x87 = false;
            assert!(crate::verify::verify(&image, &plan)
                .unwrap_err()
                .contains("x87"));
        }
        assert!(emit(&probe[2..6]).unwrap().contains("fpu_fnstcw()"));
        assert_eq!(emit(&[0xcd, 0x3d]).unwrap(), "{ fpu_wait(); }");
    }

    #[test]
    fn relocated_displacement_in_either_encoding() {
        for (bytes, site) in [
            (&[0xd9, 0x06, 0x34, 0x12][..], 2),
            (&[0xcd, 0x35, 0x06, 0x34, 0x12], 3),
            (&[0xcd, 0x3c, 0xd9, 0x06, 0x34, 0x12], 4),
        ] {
            let (mut image, i) = decode(bytes);
            image.relocs.insert(site);
            let i = reloc::patch(&image, &i).unwrap();
            let [Op::Mem { seg, disp, .. }] = i.ops[..] else {
                panic!("{i:?}")
            };
            assert_eq!(disp, i64::from(0x1234 + crate::LOAD));
            assert_eq!(seg, if site == 4 { Reg::ES } else { Reg::DS });
        }
    }
}
