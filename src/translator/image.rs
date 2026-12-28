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

/// `at` and `targets` are linear byte offsets within `Image::code`.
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
}
