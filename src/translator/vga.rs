//! Static test for images that program VGA planes or SVGA banks.

use crate::{Code, Insn, Op, Opcode, Reg};

/// Mode 13h starts as linear memory. Leaving that layout takes a sequencer
/// or graphics controller write, or a VBE mode set. Compilers load those
/// port and function numbers as immediates. The runtime stops an image that
/// reaches such a mode in any other way, so a miss cannot corrupt output.
pub fn hooks_memory(code: &Code) -> bool {
    code.values().any(|i| match (i.opcode, i.ops.as_slice()) {
        (Opcode::Mov, [Op::Reg(Reg::DX), Op::Imm(0x3ce)]) => !read_map_only(code, i),
        (Opcode::Mov, [Op::Reg(Reg::AX), Op::Imm(0x4f02)]) => true,
        (Opcode::Mov, [Op::Reg(Reg::AX | Reg::DX), Op::Imm(port)])
        | (Opcode::Push, [Op::Imm(port)]) => matches!(port, 0x3c4 | 0x3c5 | 0x3ce | 0x3cf),
        _ => false,
    })
}

/// Selecting the read plane has no effect on chain-4 memory.
fn read_map_only(code: &Code, i: &Insn) -> bool {
    code.get(&(i.at + i.bytes.len()))
        .is_some_and(|next| matches!(next.bytes.as_slice(), [0xb0, 4] | [0xb8, 4, _]))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::Image;

    fn hooks(bytes: &[u8]) -> bool {
        hooks_memory(&crate::decode::discover(&Image {
            code: bytes.to_vec(),
            cs: 0,
            ip: 0,
            relocs: Default::default(),
        }))
    }

    #[test]
    fn recognizes_plane_and_bank_setup() {
        assert!(hooks(&[0xba, 0xc4, 3, 0xb8, 4, 6, 0xef, 0xc3]));
        assert!(hooks(&[0xba, 0xce, 3, 0xb0, 5, 0xee, 0xc3]));
        assert!(hooks(&[0x68, 0xc4, 3, 0xc3])); // outportb(0x3c4, ...)
        assert!(hooks(&[0xb8, 2, 0x4f, 0xcd, 0x10, 0xc3]));
    }

    #[test]
    fn linear_images_keep_direct_memory() {
        assert!(!hooks(&[0xba, 0xc8, 3, 0xb0, 0, 0xee, 0xc3])); // DAC
        assert!(!hooks(&[0xba, 0xce, 3, 0xb0, 4, 0xef, 0xc3])); // read map select
        assert!(!hooks(&[0xbe, 0xc4, 3, 0xc3])); // MOV SI is an address
    }
}
