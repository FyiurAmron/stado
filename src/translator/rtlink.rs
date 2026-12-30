//! RTLink/Plus, single-file manager with 18-byte section descriptors.
//! Keep the MZ, each unrelocated section, and the current DOS memory view
//! separate. A link address can name different instructions in each section.
use crate::discover::{direct, linear, Address, Decoder};
use crate::{reloc, Image, Op, Opcode, Overlay, Plan, Reg, LOAD, PSP};
use std::collections::{BTreeMap, BTreeSet};
use std::ops::Range;

mod expand;
mod flow;

const COUNT: usize = 0xb17;
const TABLE: usize = 0xb1b;
const STRIDE: usize = 18;
const STARTUP: u8 = 1;
const LOADED: u8 = 2;
const CODE: u8 = 4;
const COMPRESSED: u8 = 0x20;
const PACKED_CODE: u8 = CODE | COMPRESSED;

fn word(data: &[u8], at: usize) -> u16 {
    u16::from_le_bytes([data[at], data[at + 1]])
}

fn pointer(data: &[u8], at: usize) -> Address {
    (word(data, at + 2), word(data, at))
}

struct Section {
    slot: Range<usize>,
    key: usize,
    segments: BTreeSet<u16>,
    flags_at: usize,
    flags: u8,
    dependency: Option<usize>,
    bytes: Vec<u8>,
    fixups: BTreeSet<usize>,
}

impl Section {
    fn overlaps(&self, other: &Self) -> bool {
        self.slot.start < other.slot.end && other.slot.start < self.slot.end
    }

    fn contains_code(&self, target: Address) -> bool {
        let at = linear(target);
        self.flags & CODE != 0 && self.slot.contains(&at) && at - self.slot.start < self.bytes.len()
    }

    fn loaded(&self, memory: &[u8]) -> bool {
        memory[self.flags_at] & LOADED != 0
    }

    fn install(&self, memory: &mut [u8]) -> Result<(), String> {
        let dest = &mut memory[self.slot.clone()];
        dest[..self.bytes.len()].copy_from_slice(&self.bytes);
        if self.flags & COMPRESSED == 0 {
            dest[self.bytes.len()..].fill(0);
        }
        reloc::apply(dest, &self.fixups)?;
        memory[self.flags_at] |= LOADED;
        Ok(())
    }
}

#[derive(Clone, Copy, Debug, Eq, Ord, PartialEq, PartialOrd)]
struct Site {
    section: Option<usize>, // None = resident; Some = zero-based descriptor index
    addr: Address,
}

pub(crate) struct Manager {
    base: usize,
    resident: usize,
    entry: Address,
    sections: Vec<Section>,
    gates: BTreeMap<Address, Site>,
}

/// Append each section to the decoder's address space, never to the bytes
/// loaded at process startup. DOS still runs the original overlay manager.
pub(super) fn prepare(
    file: &[u8],
    image: &mut Image,
    loaded: &[u8],
) -> Result<Option<Manager>, String> {
    let Some(mut m) = Manager::parse(file, image).map_err(|e| format!("RTLink/Plus: {e}"))? else {
        return Ok(None);
    };
    let mut memory = m.startup(loaded)?;
    for &gate in m.gates.keys() {
        m.enter(&mut memory, gate)?;
    }
    for section in m.sections.iter_mut().filter(|s| s.flags & CODE != 0) {
        section.key = image.code.len().next_multiple_of(16);
        image.code.resize(section.key, 0);
        image.code.extend_from_slice(&section.bytes);
        image
            .relocs
            .extend(section.fixups.iter().map(|&p| section.key + p));
    }
    Ok(Some(m))
}

impl Manager {
    /// This layout describes its own directory at CS:0afb. Check it and the
    /// linker identification in the resident manager before reading a trailer.
    fn parse(file: &[u8], image: &Image) -> Result<Option<Self>, String> {
        let base = linear((image.cs, 0));
        let m = &image.code[base..];
        let m = &m[..m.len().min(0x10000)];
        let tag = b".RTLink(R)/Plus";
        if image.ip != 0x678
            || m.len() < TABLE
            || usize::from(word(m, 0xafb)) != COUNT
            || usize::from(word(m, 0xafd)) != TABLE
            || usize::from(word(m, 0xaff)) != STRIDE
            || !m.windows(tag.len()).any(|s| s == tag)
        {
            return Ok(None);
        }
        let relocated = |at| image.relocs.contains(&(base + at));
        // The entry stub saves the PSP, loads its own CS into DS, calls
        // initialization, restores the original stack and far-jumps to CRT.
        let entry = pointer(m, 0x6bd);
        if m[0x682] != 0xbb
            || word(m, 0x683) != image.cs
            || !relocated(0x683)
            || m[0x6bc] != 0xea
            || !relocated(0x6bf)
            || linear(entry) >= base
        {
            return Err("invalid resident entry stub".into());
        }
        let count = usize::from(word(m, COUNT));
        let filename = TABLE + count * STRIDE + 2;
        let vectors = filename + 0x80;
        if count == 0 || vectors > m.len() || word(m, COUNT + 2) != 0 {
            return Err("invalid or unsupported section directory".into());
        }
        let sections = Self::directory(file, image, m, base, filename, count)?;
        // The relocated far call during initialization names the first
        // routine after the vectors. A single alignment byte may intervene.
        let after = linear(pointer(m, 0x70a));
        if m[0x709] != 0x9a
            || !relocated(0x70c)
            || after <= base + vectors
            || after >= base + m.len()
        {
            return Err("invalid gate table extent".into());
        }
        let mut gates = BTreeMap::new();
        let mut rows = m[vectors..after - base].chunks_exact(10);
        for (i, row) in rows.by_ref().enumerate() {
            let at = vectors + 10 * i;
            let index = usize::from(word(row, 8));
            let addr = pointer(row, 4);
            let fixups = image.relocs.range(base + at - 1..base + at + 10);
            if row[0] != 0xe8
                || (at as u16).wrapping_add(3).wrapping_add(word(row, 1)) != 0x558
                || row[3] != 0xea
                || !fixups.copied().eq([base + at + 6])
                || !sections.get(index).is_some_and(|s| s.contains_code(addr))
            {
                return Err(format!("invalid gate at {:04x}:{at:04x}", image.cs));
            }
            let target = Site {
                section: Some(index),
                addr,
            };
            gates.insert((image.cs, at as u16), target);
        }
        if gates.is_empty() || !matches!(rows.remainder(), [] | [0]) {
            return Err("invalid gate table padding".into());
        }
        Ok(Some(Self {
            base,
            resident: image.code.len(),
            entry,
            sections,
            gates,
        }))
    }

    fn directory(
        file: &[u8],
        image: &Image,
        m: &[u8],
        base: usize,
        filename: usize,
        count: usize,
    ) -> Result<Vec<Section>, String> {
        let header = usize::from(word(file, 8)) * 16;
        let mut cursor = (header + image.code.len()).next_multiple_of(16);
        let mut sections = Vec::new();
        for i in 0..count {
            let at = TABLE + i * STRIDE;
            let d = &m[at..at + STRIDE];
            let error = |why: &str| format!("overlay {}: {why}", i + 2);
            let flags = d[7];
            let dependency = word(d, 12);
            let relocations = image.relocs.range(base + at - 1..base + at + STRIDE);
            if usize::from(word(d, 14)) != i + 2
                || !relocations.copied().eq([base + at])
                || usize::from(word(d, 2)) != filename
                || !matches!(flags, STARTUP | CODE | PACKED_CODE)
            {
                return Err(error("invalid or unsupported descriptor"));
            }
            if dependency != u16::MAX && (usize::from(dependency) >= count || m[0xaee] == 0) {
                return Err(error("invalid dependency"));
            }
            let start = linear((word(d, 0), 0));
            let size = usize::from(word(d, 8)) * 16;
            if size == 0 || start < image.code.len() || start + size > (1 << 20) - linear((LOAD, 0))
            {
                return Err(error("invalid memory range"));
            }
            let table = (usize::from(word(d, 4)) | usize::from(d[6]) << 16) * 16;
            let pairs = usize::from(word(d, 10)) * 4;
            let payload = table + pairs.next_multiple_of(16);
            let stored = usize::from(word(d, 16)) * 16;
            if table != cursor
                || (flags == CODE && stored != size)
                || (flags == STARTUP && stored > size)
            {
                return Err(error("invalid file range"));
            }
            let records = file
                .get(table..table + pairs)
                .ok_or_else(|| error("truncated relocation table"))?;
            cursor = payload + stored;
            // DOS permits a short read at EOF. Only a final raw startup
            // section can have a partial last paragraph in this layout.
            if cursor > file.len()
                && (i + 1 != count
                    || flags & (STARTUP | COMPRESSED) != STARTUP
                    || cursor - file.len() >= 16)
            {
                return Err(error("truncated payload"));
            }
            let source = file
                .get(payload..cursor.min(file.len()))
                .ok_or_else(|| error("truncated payload"))?;
            let bytes = if flags & COMPRESSED != 0 {
                expand::expand(source, size).map_err(error)?
            } else {
                source.to_vec()
            };
            let mut fixups = BTreeSet::new();
            let mut segments = BTreeSet::from([word(d, 0)]);
            let limit = if flags & COMPRESSED != 0 {
                bytes.len()
            } else {
                size
            };
            for pair in records.chunks_exact(4) {
                segments.insert(word(pair, 2));
                let target = linear(pointer(pair, 0));
                if target < start || target + 2 > start + limit {
                    return Err(error("relocation outside section"));
                }
                let local = target - start;
                if fixups
                    .range(local.saturating_sub(1)..=local + 1)
                    .next()
                    .is_some()
                {
                    return Err(error("overlapping relocations"));
                }
                fixups.insert(local);
            }
            sections.push(Section {
                slot: start..start + size,
                key: 0,
                segments,
                flags_at: base + at + 7,
                flags,
                dependency: (dependency != u16::MAX).then_some(usize::from(dependency)),
                bytes,
                fixups,
            });
        }
        if cursor < file.len() {
            return Err("unexpected bytes after last overlay".into());
        }
        // A dependency must be able to coexist with the entire path that
        // requested it. Check even descriptors with no gate of their own.
        for i in 0..count {
            let mut occupied = BTreeMap::new();
            let mut next = Some(i);
            while let Some(index) = next {
                let part = &sections[index];
                if occupied
                    .range(..part.slot.end)
                    .next_back()
                    .is_some_and(|(_, &end)| end > part.slot.start)
                {
                    return Err(format!(
                        "overlay {}: cyclic or overlapping dependency",
                        i + 2
                    ));
                }
                occupied.insert(part.slot.start, part.slot.end);
                next = part.dependency;
            }
        }
        Ok(sections)
    }

    fn startup(&self, resident: &[u8]) -> Result<Vec<u8>, String> {
        let mut memory = resident.to_vec();
        memory.resize(self.sections.iter().map(|s| s.slot.end).max().unwrap(), 0);
        for at in [self.base + 0x982, self.base + 0x984] {
            memory[at..at + 2].copy_from_slice(&PSP.to_le_bytes());
        }
        for (i, section) in self.sections.iter().enumerate() {
            if section.flags & STARTUP != 0 {
                self.select(&mut memory, i)?;
            }
        }
        Ok(memory)
    }

    fn select(&self, memory: &mut [u8], index: usize) -> Result<(), String> {
        let mut next = Some(index);
        while let Some(i) = next {
            let section = &self.sections[i];
            if !section.loaded(memory) {
                for old in &self.sections {
                    if section.overlaps(old) {
                        memory[old.flags_at] &= !LOADED;
                    }
                }
                section.install(memory)?;
            }
            // The manager follows this link even for an already loaded section.
            next = section.dependency;
        }
        Ok(())
    }

    fn active(&self, memory: &[u8], addr: Address) -> Option<usize> {
        self.sections
            .iter()
            .position(|s| s.loaded(memory) && s.contains_code(addr))
    }

    fn enter(&self, memory: &mut [u8], gate: Address) -> Result<Site, String> {
        let at = linear(gate);
        let index = usize::from(word(memory, at + 8));
        let (cs, ip) = pointer(memory, at + 4);
        let addr = (cs.wrapping_sub(LOAD), ip);
        let target = Site {
            section: Some(index),
            addr,
        };
        if self.gates.get(&gate) != Some(&target) {
            return Err("corrupt relocated gate".into());
        }
        self.select(memory, index)?;
        if self.active(memory, addr) != Some(index) {
            return Err("gate target is not active".into());
        }
        Ok(target)
    }

    fn key(&self, site: Site) -> usize {
        let at = linear(site.addr);
        match site.section {
            None => at,
            Some(i) => self.sections[i].key + (at - self.sections[i].slot.start),
        }
    }

    fn keys(&self, section: Option<usize>) -> Range<usize> {
        match section {
            None => 0..self.resident,
            Some(i) => {
                let part = &self.sections[i];
                part.key..part.key + part.bytes.len()
            }
        }
    }

    // CS-relative tables belong to the caller's section. A guest offset
    // must not read across its end into a different bank's decoder bytes.
    fn cs_key(&self, site: Site, off: u16, len: usize) -> Option<usize> {
        let keys = self.keys(site.section);
        let origin = site.section.map_or(0, |i| self.sections[i].slot.start);
        let key = keys.start + linear((site.addr.0, off)).checked_sub(origin)?;
        (key + len <= keys.end && usize::from(off) + len <= 0x10000).then_some(key)
    }

    fn targets(&self, site: Site, addr: Address) -> Vec<Site> {
        if linear(addr) < self.resident {
            return vec![Site {
                section: None,
                addr,
            }];
        }
        let (cs, ip) = site.addr;
        if let Some(&target) = self.gates.get(&(cs, ip.wrapping_sub(3))) {
            return vec![target];
        }
        let mut owner = site.section;
        while let Some(i) = owner {
            if self.sections[i].contains_code(addr) {
                return vec![Site {
                    section: owner,
                    addr,
                }];
            }
            owner = self.sections[i].dependency;
        }
        // For an ungated transfer the high word of a fixup pair provides
        // evidence for a segment in the section. Several may have that CS;
        // keep all credible function entries and dispatch by the loaded bit.
        let mut candidates: Vec<_> = self
            .sections
            .iter()
            .enumerate()
            .filter(|(_, s)| s.contains_code(addr) && s.segments.contains(&addr.0))
            .map(|(i, _)| Site {
                section: Some(i),
                addr,
            })
            .collect();
        if candidates.len() > 1 {
            candidates.retain(|candidate| {
                let part = &self.sections[candidate.section.unwrap()];
                flow::entry(&part.bytes, linear(addr) - part.slot.start)
            });
        }
        candidates
    }

    pub(crate) fn discover(&self, image: &Image) -> Result<Plan, String> {
        let decoder = Decoder::new(false)?;
        let mut plan = Plan::default();
        for s in self.sections.iter().filter(|s| s.flags & CODE != 0) {
            plan.overlays.push(Overlay {
                slot: s.slot.start,
                len: s.bytes.len(),
                flags: s.flags_at,
                key: s.key,
            });
        }
        let mut pending: Vec<_> = self
            .gates
            .keys()
            .copied()
            .chain([(image.cs, image.ip), self.entry])
            .map(|addr| Site {
                section: None,
                addr,
            })
            .collect();
        plan.roots.extend(pending.iter().map(|&s| self.key(s)));
        let mut visited = BTreeSet::new();
        let mut flow = flow::Flow::new(self, image, &decoder);
        loop {
            while let Some(site) = pending.pop() {
                if !visited.insert(site) {
                    continue;
                }
                let (cs, ip) = site.addr;
                let at = linear(site.addr);
                let (bytes, origin) = match site.section {
                    None => (&image.code[..self.resident], 0),
                    Some(i) => (&self.sections[i].bytes[..], self.sections[i].slot.start),
                };
                let Some(mut insn) = at
                    .checked_sub(origin)
                    .and_then(|p| decoder.decode(bytes, p))
                else {
                    return Err(format!(
                        "RTLink/Plus: invalid instruction at {cs:04x}:{ip:04x} in {:?}",
                        site.section.map(|i| i + 2)
                    ));
                };
                let key = self.key(site);
                insn.at = key;
                if insn
                    .ops
                    .iter()
                    .any(|op| matches!(op, Op::Mem { seg: Reg::CS, .. }))
                {
                    plan.cs_at.entry(key).or_default().insert(usize::from(cs));
                }
                let next = (cs, ip.wrapping_add(insn.bytes.len() as u16));
                flow.inspect(site, &mut insn, &mut plan, &mut pending)?;
                if insn.fallthrough {
                    if ip.checked_add(insn.bytes.len() as u16).is_none() {
                        return Err(format!("RTLink/Plus: wrapping fallthrough at {key:#x}"));
                    }
                    if insn.opcode.is_call() {
                        plan.roots.insert(key + insn.bytes.len());
                    }
                    pending.push(Site { addr: next, ..site });
                }
                if key == self.base + 0x310
                    && insn.bytes == [0x75, 0x36]
                    && image.code[..key].ends_with(&[0x2e, 0xf6, 0x47, 7, COMPRESSED])
                    && self.sections.iter().all(|s| s.flags & COMPRESSED == 0)
                {
                    // TEST CS:[BX+7],20h; JNZ compressed. The linker omits
                    // the decompressor and leaves its call operand null.
                    plan.guarded.insert(key, false);
                } else if let Some(addr) = direct(&insn, next) {
                    if matches!(insn.opcode, Opcode::Lcall | Opcode::Ljmp)
                        && !image.relocs.contains(&(insn.at + insn.bytes.len() - 2))
                    {
                        return Err(format!("RTLink/Plus: absolute far target at {key:#x}"));
                    }
                    let targets = self.targets(site, addr);
                    if targets.is_empty() {
                        return Err(format!(
                            "RTLink/Plus: no static destination for {cs:04x}:{ip:04x} ({key:#x}) -> {:04x}:{:04x}",
                            addr.0, addr.1
                        ));
                    }
                    for target in targets {
                        insn.targets.push(self.key(target));
                        pending.push(target);
                    }
                }
                let i = plan.code.entry(key).or_insert_with(|| insn.clone());
                for dest in insn.targets {
                    if !i.targets.contains(&dest) {
                        i.targets.push(dest);
                    }
                }
            }
            flow.resolve(&mut plan, &visited, &mut pending)?;
            if pending.is_empty() {
                break;
            }
        }
        flow.check_stores(&mut plan)?;
        plan.x87 = plan.code.values().any(crate::fpu::required);
        Ok(plan)
    }
}

#[cfg(test)]
mod tests;
