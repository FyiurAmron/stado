//! DOS/4GW Linear Executables. Use the preferred object bases as the flat
//! address space for static analysis. These are not real-mode segments.
use crate::mz;
use std::borrow::Cow;
use std::collections::BTreeMap;
use std::ops::Range;

mod discover;
mod fixup;
mod indirect;
mod literals;
mod lower;
mod native;
mod vectors;

const HEADER_SIZE: usize = 0xc4;
const PAGE_SIZE: usize = 4096;
const WRITE: u32 = 2;
const EXECUTE: u32 = 4;
const BIG: u32 = 0x2000;

struct Object {
    base: u32,
    size: u32,
    flags: u32,
    pages: Range<usize>,
}

struct Page<'a> {
    bytes: Cow<'a, [u8]>,
    /// Only file-backed bytes may be decoded. Relocations in zero-fill
    /// pages can initialize data, but do not make those pages code.
    file_len: usize,
}

struct Address {
    object: usize,
    offset: u32,
    linear: u32,
}

pub(super) struct Image<'a> {
    header: usize,
    objects: Vec<Object>,
    by_base: BTreeMap<u32, usize>,
    pages: Vec<Page<'a>>,
    entry: Address,
    stack: Address,
    records: usize,
    fixups: usize,
    /// Full-width internal pointers, indexed by the relocated source address.
    pointers: BTreeMap<u32, u32>,
}

// Only used on fixed-size headers and records after checking their lengths.
fn dword(data: &[u8], at: usize) -> u32 {
    u32::from_le_bytes(data[at..at + 4].try_into().unwrap())
}

/// BW's pointer is absolute. Both e_lfanew and the LE data pages are
/// relative to the inner MZ; the loader tables are relative to the LE.
fn bound_header(data: &[u8], at: usize) -> Result<(usize, usize), String> {
    let bw = data
        .get(at..at + 0x20)
        .ok_or("truncated DOS/4GW BW header")?;
    let origin = dword(bw, 0x1c) as usize;
    if origin < at + bw.len() || origin >= data.len() {
        return Err("invalid DOS/4GW BW next-header offset".into());
    }
    let inner = &data[origin..];
    let module = mz::module_range(inner).map_err(|e| format!("DOS/4GW inner MZ: {e}"))?;
    if module.start < 0x40 {
        return Err("missing DOS/4GW inner MZ extended header".into());
    }
    let le = dword(inner, 0x3c) as usize;
    if le < module.end || !inner.get(le..).is_some_and(|s| s.starts_with(b"LE")) {
        return Err("invalid DOS/4GW inner MZ pointer to LE header".into());
    }
    Ok((origin, le))
}

fn locate(data: &[u8]) -> Result<Option<(usize, usize)>, String> {
    let outer = mz::module_range(data)?;
    if data[outer.end..].starts_with(b"BW") {
        // Two bytes can also start ordinary MZ overlay data. Require the
        // full header chain or an identifiable extender stub before treating
        // a malformed chain as a DOS/4GW error.
        match bound_header(data, outer.end) {
            Ok(pair) => return Ok(Some(pair)),
            Err(e) if data[outer.clone()].windows(6).any(|s| s == b"DOS/4G") => return Err(e),
            Err(_) => {}
        }
    }

    // An unbound extended MZ can point directly at an LE. Do not search
    // ordinary overlays for signatures or interpret MZ relocations as pointers.
    if outer.start >= 0x40 && u16::from_le_bytes([data[24], data[25]]) >= 0x40 {
        let le = dword(data, 0x3c) as usize;
        if le >= outer.end && data.get(le..).is_some_and(|s| s.starts_with(b"LE")) {
            return Ok(Some((0, le)));
        }
    }
    Ok(None)
}

fn table<'a>(
    data: &'a [u8],
    extent: Range<usize>,
    size: usize,
    name: &str,
) -> Result<&'a [u8], String> {
    data.get(extent)
        .and_then(|s| s.get(..size))
        .ok_or_else(|| format!("invalid LE {name} table range"))
}

fn objects(table: &[u8], page_count: usize) -> Result<(Vec<Object>, BTreeMap<u32, usize>), String> {
    let mut objects = Vec::new();
    let mut by_base = BTreeMap::new();
    let mut assigned = vec![false; page_count];
    for (i, row) in table.chunks_exact(24).enumerate() {
        let size = dword(row, 0);
        let base = dword(row, 4);
        let flags = dword(row, 8);
        let first = dword(row, 12) as usize;
        let count = dword(row, 16) as usize;
        if size == 0 || base.checked_add(size - 1).is_none() || base as usize % PAGE_SIZE != 0 {
            return Err(format!("invalid LE object {} address range", i + 1));
        }
        if by_base.insert(base, i).is_some() {
            return Err("overlapping LE objects".into());
        }
        let start = first.saturating_sub(1);
        if (first == 0 && count != 0)
            || count > (size as usize).div_ceil(PAGE_SIZE)
            || start.saturating_add(count) > page_count
        {
            return Err(format!("invalid LE object {} page range", i + 1));
        }
        let pages = start..start + count;
        if assigned[pages.clone()].contains(&true) {
            return Err("overlapping LE object page ranges".into());
        }
        assigned[pages.clone()].fill(true);
        objects.push(Object {
            base,
            size,
            flags,
            pages,
        });
    }
    if assigned.contains(&false) {
        return Err("unassigned LE page".into());
    }
    let mut end = 0;
    for &i in by_base.values() {
        let obj = &objects[i];
        if u64::from(obj.base) < end {
            return Err("overlapping LE objects".into());
        }
        end = u64::from(obj.base) + u64::from(obj.size);
    }
    Ok((objects, by_base))
}

fn pages<'a>(map: &[u8], data: &'a [u8], last: usize) -> Result<Vec<Page<'a>>, String> {
    let physical = map.chunks_exact(4).filter(|p| p[3] == 0).count();
    let mut used = vec![false; physical];
    let mut pages = Vec::new();
    for page in map.chunks_exact(4) {
        // LE page numbers are 24-bit, big endian and one-based.
        let n = u32::from_be_bytes([0, page[0], page[1], page[2]]) as usize;
        if page[3] == 3 && n == 0 {
            pages.push(Page {
                bytes: Cow::Borrowed(&[0; PAGE_SIZE]),
                file_len: 0,
            });
            continue;
        }
        if page[3] != 0 {
            return Err(format!("unsupported LE page type {:#x}", page[3]));
        }
        if n == 0 || n > physical || used[n - 1] {
            return Err(format!("invalid or repeated LE physical page {n}"));
        }
        used[n - 1] = true;
        let len = if n == physical && last != 0 {
            last
        } else {
            PAGE_SIZE
        };
        let src = data
            .get((n - 1) * PAGE_SIZE..)
            .and_then(|s| s.get(..len))
            .ok_or_else(|| format!("truncated LE physical page {n}"))?;
        let bytes = if len == PAGE_SIZE {
            Cow::Borrowed(src)
        } else {
            let mut padded = src.to_vec();
            padded.resize(PAGE_SIZE, 0);
            Cow::Owned(padded)
        };
        pages.push(Page {
            bytes,
            file_len: len,
        });
    }
    Ok(pages)
}

fn address(objects: &[Object], header: &[u8], stack: bool) -> Result<Address, String> {
    let (at, kind) = if stack {
        (0x20, "stack")
    } else {
        (0x18, "entry")
    };
    let number = dword(header, at) as usize;
    let offset = dword(header, at + 4);
    let object = number
        .checked_sub(1)
        .filter(|&i| i < objects.len())
        .ok_or_else(|| format!("invalid LE {kind} object {number}"))?;
    let obj = &objects[object];
    let access = if stack { WRITE } else { EXECUTE };
    if obj.flags & BIG == 0 || obj.flags & access == 0 {
        return Err(format!("invalid 32-bit LE {kind} object attributes"));
    }
    // ESP may point just past the object; EIP must name an instruction.
    if offset > obj.size || (!stack && offset == obj.size) {
        return Err(format!(
            "LE {kind} offset {offset:#x} outside object {number}"
        ));
    }
    let linear = obj.base.checked_add(offset).ok_or("LE address overflow")?;
    Ok(Address {
        object,
        offset,
        linear,
    })
}

pub(super) fn load(data: &[u8]) -> Result<Option<Image<'_>>, String> {
    let Some((origin, le)) = locate(data)? else {
        return Ok(None);
    };
    let module = &data[origin..];
    let header = module[le..]
        .get(..HEADER_SIZE)
        .ok_or("truncated LE header")?;
    let field = |at| dword(header, at) as usize;
    if header[2..8] != [0; 6] || !matches!(u16::from_le_bytes([header[8], header[9]]), 2..=4) {
        return Err("unsupported LE byte order, format level or CPU".into());
    }
    let page_count = field(0x14);
    let last = field(0x2c);
    if !(1..=1 << 20).contains(&page_count) || field(0x28) != PAGE_SIZE || last > PAGE_SIZE {
        return Err("invalid or unsupported LE page geometry".into());
    }
    if field(0x74) != 0 {
        return Err("unsupported LE imports".into());
    }
    let data_at = field(0x80);
    let tables = module
        .get(le..data_at)
        .ok_or("invalid LE data page offset")?;
    let obj_at = field(0x40);
    let map_at = field(0x48);
    let fixup_at = field(0x68);
    let fixup_size = field(0x30);
    let loader_end = obj_at.saturating_add(field(0x38));
    if obj_at < HEADER_SIZE || field(0x44) == 0 || loader_end > tables.len() {
        return Err("invalid LE loader section".into());
    }
    let map_end = if fixup_size == 0 {
        loader_end
    } else {
        loader_end.min(fixup_at)
    };
    let object_table = table(
        tables,
        obj_at..map_at,
        field(0x44).saturating_mul(24),
        "object",
    )?;
    let map = table(tables, map_at..map_end, page_count * 4, "page map")?;
    let (objects, by_base) = objects(object_table, page_count)?;
    let entry = address(&objects, header, false)?;
    let stack = address(&objects, header, true)?;
    let mut image = Image {
        header: origin + le,
        objects,
        by_base,
        pages: pages(map, &module[data_at..], last)?,
        entry,
        stack,
        records: 0,
        fixups: 0,
        pointers: BTreeMap::new(),
    };
    if fixup_size != 0 {
        let records = field(0x6c);
        let end = fixup_at.saturating_add(fixup_size);
        let imports = field(0x70);
        let limit = if imports == 0 { end } else { imports };
        if limit > end || end > tables.len() {
            return Err("invalid LE fixup section".into());
        }
        let index = table(
            tables,
            fixup_at..records,
            (page_count + 1) * 4,
            "fixup page",
        )?;
        let records = tables
            .get(records..limit)
            .ok_or("invalid LE fixup record table range")?;
        fixup::apply(&mut image, index, records)?;
    } else if fixup_at != 0 || field(0x6c) != 0 {
        return Err("missing LE fixup section".into());
    }
    Ok(Some(image))
}

impl Image<'_> {
    fn object_at(&self, addr: u32) -> Option<&Object> {
        let (_, &index) = self.by_base.range(..=addr).next_back()?;
        let obj = &self.objects[index];
        (addr - obj.base < obj.size).then_some(obj)
    }

    // A flat data selector must also see conventional memory (including the
    // BIOS data area and VGA). Move low-based modules as a unit. Relative
    // branches and the low words of internal pointers stay unchanged.
    fn reserve_low_memory(&mut self) -> Result<(), String> {
        const BIAS: u32 = 1 << 20;
        if self.by_base.keys().all(|&base| base >= BIAS) {
            return Ok(());
        }
        let move_up = |v: u32| v.checked_add(BIAS).ok_or("LE relocation exceeds 32 bits");
        for (&source, &value) in &self.pointers {
            let obj = self.object_at(source).unwrap();
            let offset = (source - obj.base) as usize;
            let range = obj.pages.clone();
            let pages = &mut self.pages[range];
            for (at, byte) in (offset..).zip(move_up(value)?.to_le_bytes()) {
                pages[at / PAGE_SIZE].bytes.to_mut()[at % PAGE_SIZE] = byte;
            }
        }
        self.pointers = self
            .pointers
            .iter()
            .map(|(&at, &target)| Ok((move_up(at)?, move_up(target)?)))
            .collect::<Result<_, &str>>()?;
        self.by_base.clear();
        for (index, obj) in self.objects.iter_mut().enumerate() {
            move_up(obj.base + (obj.size - 1))?;
            obj.base = move_up(obj.base)?;
            self.by_base.insert(obj.base, index);
        }
        self.stack.linear = move_up(self.stack.linear)?;
        self.entry.linear = move_up(self.entry.linear)?;
        Ok(())
    }

    /// Read up to the object limit. Pages beyond the page map are BSS;
    /// avoid allocating an entire virtual object just to represent zeros.
    fn read(&self, obj: &Object, offset: usize, out: &mut [u8]) -> usize {
        let len = out.len().min((obj.size as usize).saturating_sub(offset));
        let pages = &self.pages[obj.pages.clone()];
        for (i, byte) in out[..len].iter_mut().enumerate() {
            let at = offset + i;
            *byte = pages
                .get(at / PAGE_SIZE)
                .map_or(0, |p| p.bytes[at % PAGE_SIZE]);
        }
        len
    }

    fn summary(&self, walk: &discover::Walk) -> String {
        let mut message = format!(
            "DOS/4GW LE at {:#x}: {} objects, {} pages, {} fixup records ({} unique)\n\
             entry {}:{:08x} (preferred {:#010x}), stack {}:{:08x} (preferred {:#010x})\n\
             direct walk: {} instructions, {} indirect calls, {} indirect jumps",
            self.header,
            self.objects.len(),
            self.pages.len(),
            self.records,
            self.fixups,
            self.entry.object + 1,
            self.entry.offset,
            self.entry.linear,
            self.stack.object + 1,
            self.stack.offset,
            self.stack.linear,
            walk.plan.code.len(),
            walk.calls.len(),
            walk.jumps.len(),
        );
        for (vector, count) in &walk.interrupts {
            message.push_str(&format!("\nINT {vector:02x}h: {count} sites"));
        }
        message
    }
}

#[cfg(test)]
mod tests;
