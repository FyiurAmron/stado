//! Resident offsets are linear byte offsets from the MZ load base. Numbered
//! overlays get distinct ranges after the resident image, only in the compiler.

use crate::Insn;
use std::collections::{BTreeMap, BTreeSet};

pub const PSP: u16 = 0x1000;
pub const LOAD: u16 = PSP + 0x10;

pub type Code = BTreeMap<usize, Insn>;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Driver {
    pub(crate) file: Vec<u8>,
    pub(crate) header: usize,
    pub(crate) first: usize,
    pub(crate) exports: Vec<u16>,
    pub(crate) relocs: BTreeSet<usize>,
    pub(crate) base: usize,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Link {
    pub frame: u16,
    pub resident: usize,
    pub modules: BTreeMap<u8, std::ops::Range<usize>>,
    pub drivers: Vec<Driver>,
}

/// One overlay's runtime slot and its unique range of static block keys.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Overlay {
    pub slot: usize,
    pub len: usize,
    pub flags: usize,
    pub key: usize,
}

#[derive(Default, Debug, Clone)]
pub struct Plan {
    pub sound_modules: Vec<Driver>,
    pub link: Option<Link>,
    pub overlays: Vec<Overlay>,
    /// Conditional edges excluded by loader metadata. The generated block
    /// checks the condition at runtime before taking its only successor.
    pub guarded: BTreeMap<usize, bool>,
    pub irq: bool,
    /// Resident INT 33h callbacks. Keep the segment as well as the offset:
    /// a different CS alias can change the handler's near transfers.
    pub mouse: BTreeSet<(u16, u16)>,
    /// The image computes with x87, so it needs a present coprocessor.
    pub x87: bool,
    /// All CS values observed at explicit CS-relative memory accesses.
    pub cs_at: BTreeMap<usize, BTreeSet<usize>>,
    pub code: Code,
    /// Entry, computed destinations and call continuations.
    pub roots: BTreeSet<usize>,
    /// Statically recovered destinations grouped by transfer site.
    pub indirect: BTreeMap<usize, BTreeSet<usize>>,
    /// Replacement C statements, executed with IP advanced past the site.
    pub seams: BTreeMap<usize, String>,
}
