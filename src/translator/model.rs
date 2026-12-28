//! Offsets in the plan are linear byte offsets from the MZ load base.

use crate::Insn;
use std::collections::{BTreeMap, BTreeSet};

pub const PSP: u16 = 0x1000;
pub const LOAD: u16 = PSP + 0x10;

pub type Code = BTreeMap<usize, Insn>;

#[derive(Default, Debug, Clone)]
pub struct Plan {
    pub irq: bool,
    /// The image computes with x87, so it needs a present coprocessor.
    pub x87: bool,
    /// All CS values observed at explicit CS-relative memory accesses.
    pub cs_at: BTreeMap<usize, BTreeSet<u16>>,
    pub code: Code,
    /// Entry, computed destinations and call continuations.
    pub roots: BTreeSet<usize>,
    /// Statically recovered destinations grouped by transfer site.
    pub indirect: BTreeMap<usize, BTreeSet<usize>>,
    /// Replacement C statements, executed with IP advanced past the site.
    pub seams: BTreeMap<usize, String>,
}
