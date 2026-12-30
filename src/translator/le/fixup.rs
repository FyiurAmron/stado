//! Internal, non-additive offset fixups. Each page has its own bounded
//! stream; a field straddling a page boundary occurs in both streams.
use super::{dword, Image, Object, PAGE_SIZE};

#[derive(Clone, Copy, PartialEq, Eq)]
struct Fixup {
    page: usize,
    at: usize,
    width: usize,
    target: usize,
    offset: u32,
}

fn parse(mut records: &[u8], page: usize, out: &mut Vec<Fixup>) -> Result<(), String> {
    while !records.is_empty() {
        let &[kind, flags, lo, hi] = records.first_chunk().ok_or("truncated LE fixup")?;
        let width = match kind {
            5 => 2,
            7 => 4,
            _ => return Err(format!("unsupported LE fixup source type {kind:#x}")),
        };
        // The size of the encoded target offset is independent of the
        // width of the field being patched.
        if flags & !0x50 != 0 {
            return Err(format!("unsupported LE fixup target flags {flags:#x}"));
        }
        let ordinal_size = if flags & 0x40 != 0 { 2 } else { 1 };
        let offset_size = if flags & 0x10 != 0 { 4 } else { 2 };
        let len = 4 + ordinal_size + offset_size;
        let record = records.get(..len).ok_or("truncated LE fixup target")?;
        records = &records[len..];
        let target = if ordinal_size == 1 {
            usize::from(record[4])
        } else {
            usize::from(u16::from_le_bytes([record[4], record[5]]))
        };
        let dest = &record[4 + ordinal_size..];
        let offset = if offset_size == 2 {
            u32::from(u16::from_le_bytes([dest[0], dest[1]]))
        } else {
            dword(dest, 0)
        };
        let source = isize::from(i16::from_le_bytes([lo, hi]));
        if source <= -(width as isize) || source >= PAGE_SIZE as isize {
            return Err("LE fixup source does not touch its page".into());
        }
        let at = (page * PAGE_SIZE)
            .checked_add_signed(source)
            .ok_or("LE fixup source before object")?;
        out.push(Fixup {
            page,
            at,
            width,
            target,
            offset,
        });
    }
    Ok(())
}

fn value(fixup: Fixup, objects: &[Object]) -> Result<u32, String> {
    let target = fixup
        .target
        .checked_sub(1)
        .and_then(|i| objects.get(i))
        .ok_or("invalid LE fixup target object")?;
    // End labels are valid pointer values, including one past a 16-bit stub.
    if fixup.offset > target.size {
        return Err("LE fixup target offset outside object".into());
    }
    // DOS/4GW also adds the linear base for a 16-bit source. The store
    // below copies only the low word in that case.
    target
        .base
        .checked_add(fixup.offset)
        .ok_or_else(|| "LE fixup target overflow".into())
}

pub(super) fn apply(image: &mut Image, index: &[u8], records: &[u8]) -> Result<(), String> {
    if dword(index, 0) != 0 || dword(index, index.len() - 4) as usize != records.len() {
        return Err("invalid LE fixup page table endpoints".into());
    }
    for obj in &image.objects {
        let mut fixups = Vec::new();
        for (page, logical) in obj.pages.clone().enumerate() {
            let start = dword(index, logical * 4) as usize;
            let end = dword(index, logical * 4 + 4) as usize;
            let stream = records
                .get(start..end)
                .ok_or("invalid LE fixup page range")?;
            parse(stream, page, &mut fixups)?;
        }
        image.records += fixups.len();
        fixups.sort_unstable_by_key(|f| (f.at, f.page));
        let pages = &mut image.pages[obj.pages.clone()];
        let mut previous_end = 0;
        let mut fixes = fixups.into_iter();
        while let Some(f) = fixes.next() {
            let end =
                f.at.checked_add(f.width)
                    .ok_or("LE fixup source overflow")?;
            if end > obj.size as usize || (end - 1) / PAGE_SIZE >= pages.len() {
                return Err("LE fixup source outside object pages".into());
            }
            if f.at < previous_end || f.page != f.at / PAGE_SIZE {
                return Err("overlapping or unpaired LE fixup".into());
            }
            if (end - 1) / PAGE_SIZE != f.page
                && fixes.next()
                    != Some(Fixup {
                        page: f.page + 1,
                        ..f
                    })
            {
                return Err("missing or inconsistent crossing LE fixup".into());
            }
            let target = value(f, &image.objects)?;
            if f.width == 4 {
                image.pointers.insert(obj.base + f.at as u32, target);
            }
            let bytes = target.to_le_bytes();
            for (at, &byte) in (f.at..end).zip(&bytes) {
                pages[at / PAGE_SIZE].bytes.to_mut()[at % PAGE_SIZE] = byte;
            }
            previous_end = end;
            image.fixups += 1;
        }
    }
    Ok(())
}
