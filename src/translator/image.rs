use crate::{Opcode, Prefixes, Reg};
use std::collections::BTreeSet;

/// Unrelocated MZ load image. Relocations identify the first byte of each word.
#[derive(Clone, Debug)]
pub struct Image {
    pub code: Vec<u8>,
    pub cs: u16,
    pub ip: u16,
    pub relocs: BTreeSet<usize>,
}

/// `at` and `targets` are offsets within `Image::code` for MZ images,
/// or flat linear addresses for LE images.
#[derive(Clone, Debug)]
pub struct Insn {
    pub at: usize,
    pub bytes: Vec<u8>,
    pub opcode: Opcode,
    pub prefixes: Prefixes,
    pub ops: Vec<Op>,
    pub targets: Vec<usize>,
    pub fallthrough: bool,
    pub control: bool,
}

impl Insn {
    pub(crate) fn is(&self, opcode: Opcode, ops: &[Op]) -> bool {
        self.opcode == opcode && self.ops == ops && self.prefixes == Prefixes::default()
    }
}

/// A 16-bit memory operand with the default segment and no index.
pub(crate) fn mem(base: Reg, disp: i64, width: u8) -> Op {
    Op::Mem {
        seg: if base == Reg::BP { Reg::SS } else { Reg::DS },
        base,
        index: Reg::Absent,
        disp,
        width,
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Op {
    Reg(Reg),
    /// Near branches carry a signed displacement relative to the next IP.
    Imm(i64),
    /// The segment includes the default; absent base or index names are empty.
    Mem {
        seg: Reg,
        base: Reg,
        index: Reg,
        disp: i64,
        width: u8,
    },
    /// Protected-mode address with a scaled index. Segment registers hold
    /// selectors, and the offset wraps at 32 bits.
    Mem32 {
        seg: Reg,
        base: Reg,
        index: Reg,
        scale: u8,
        disp: u32,
        width: u8,
    },
}
