use crate::{reloc, Image};
use std::collections::{BTreeMap, BTreeSet};

const HEADER_LEN: usize = 28;

/// Registers and unrelocated bytes at the program entry, after any unpacking.
pub(crate) struct Executable<'a> {
    pub image: Image,
    pub ss: u16,
    pub sp: u16,
    pub overlays: BTreeMap<u8, Overlay<'a>>,
    pub drivers: Vec<crate::Driver>,
}

/// Microsoft LINK stores the frame relative to the program load base, but
/// the offsets in these single-frame overlays index the overlay's own bytes.
pub(crate) struct Overlay<'a> {
    pub code: &'a [u8],
    pub frame: Option<u16>,
    pub relocs: BTreeSet<usize>,
}

struct Module<'a> {
    code: &'a [u8],
    table: &'a [u8],
    next: usize,
}

fn word(data: &[u8], at: usize) -> u16 {
    u16::from_le_bytes([data[at], data[at + 1]])
}

/// The declared end also locates the BW header in a bound DOS/4GW program.
pub(super) fn module_range(data: &[u8]) -> Result<std::ops::Range<usize>, String> {
    if data.len() < HEADER_LEN || &data[..2] != b"MZ" {
        return Err("missing or truncated MZ header".into());
    }
    let last = usize::from(word(data, 2));
    let pages = usize::from(word(data, 4));
    if pages == 0 || last >= 512 {
        return Err(format!("invalid MZ size: {pages} pages, last page {last}"));
    }
    let end = (pages - 1) * 512 + if last == 0 { 512 } else { last };
    let header = usize::from(word(data, 8)) * 16;
    if header < HEADER_LEN || header >= end || end > data.len() {
        return Err("invalid MZ header size or truncated load module".into());
    }
    Ok(header..end)
}

fn module(data: &[u8]) -> Result<Module<'_>, String> {
    let range = module_range(data)?;
    let header = range.start;
    let end = range.end;
    let count = usize::from(word(data, 6));
    let table = if count == 0 {
        &[][..]
    } else {
        let start = usize::from(word(data, 24));
        let limit = start + count * 4;
        if start < HEADER_LEN || limit > header {
            return Err("MZ relocation table outside header".into());
        }
        &data[start..limit]
    };
    Ok(Module {
        code: &data[header..end],
        table,
        next: end.next_multiple_of(512),
    })
}

fn overlays(mut tail: &[u8]) -> Result<BTreeMap<u8, Overlay<'_>>, String> {
    let mut modules = BTreeMap::new();
    // Other linkers append arbitrary data. Only a sector-aligned MZ with a
    // nonzero overlay number identifies a LINK module, never a scan for MZ.
    while tail.starts_with(b"MZ") {
        if tail.len() < HEADER_LEN {
            if modules.is_empty() {
                break;
            }
            return Err("truncated LINK overlay header".into());
        }
        if word(tail, 26) == 0 {
            break;
        }
        let number = u8::try_from(word(tail, 26)).map_err(|_| "LINK overlay number exceeds 255")?;
        let part = module(tail).map_err(|e| format!("LINK overlay {number}: {e}"))?;
        let mut frame = None;
        let mut relocs = BTreeSet::new();
        for fixup in part.table.chunks_exact(4) {
            let segment = word(fixup, 2);
            if *frame.get_or_insert(segment) != segment {
                return Err(format!(
                    "unsupported multiple frames in LINK overlay {number}"
                ));
            }
            let at = usize::from(word(fixup, 0));
            if at + 2 > part.code.len() {
                return Err(format!(
                    "LINK overlay {number}: relocation at {at:#x} outside overlay"
                ));
            }
            if relocs.range(at.saturating_sub(1)..=at + 1).next().is_some() {
                return Err(format!(
                    "LINK overlay {number}: overlapping relocation at {at:#x}"
                ));
            }
            relocs.insert(at);
        }
        let end = reloc::linear(frame.unwrap_or(0), 0) + part.code.len();
        if end > (1 << 20) - reloc::linear(crate::LOAD, 0) {
            return Err(format!("LINK overlay {number} exceeds guest memory"));
        }
        let overlay = Overlay {
            code: part.code,
            frame,
            relocs,
        };
        if modules.insert(number, overlay).is_some() {
            return Err(format!("duplicate LINK overlay {number}"));
        }
        tail = tail.get(part.next..).unwrap_or_default();
    }
    Ok(modules)
}

pub fn parse(data: &[u8]) -> Result<Executable<'_>, String> {
    let resident = module(data)?;
    let cs = word(data, 22);
    let ip = word(data, 20);
    if reloc::linear(cs, ip) >= resident.code.len() {
        return Err(format!("MZ entry {cs:04x}:{ip:04x} outside load module"));
    }
    let mut relocs = BTreeSet::new();
    for fixup in resident.table.chunks_exact(4) {
        let at = reloc::linear(word(fixup, 2), word(fixup, 0));
        if at + 2 > resident.code.len() {
            return Err(format!("MZ relocation word at {at:#x} outside load module"));
        }
        relocs.insert(at);
    }
    let mut exe = Executable {
        image: Image {
            code: resident.code.to_vec(),
            cs,
            ip,
            relocs,
        },
        ss: word(data, 14),
        sp: word(data, 16),
        overlays: overlays(data.get(resident.next..).unwrap_or_default())?,
        drivers: Vec::new(),
    };
    crate::exepack::expand(&mut exe)?;
    Ok(exe)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn put(data: &mut [u8], at: usize, value: u16) {
        data[at..at + 2].copy_from_slice(&value.to_le_bytes());
    }

    fn sample() -> Vec<u8> {
        let mut data = vec![0; 512 + 8];
        data[..2].copy_from_slice(b"MZ");
        put(&mut data, 2, 8);
        put(&mut data, 4, 2);
        put(&mut data, 6, 1);
        put(&mut data, 8, 2);
        put(&mut data, 20, 7);
        put(&mut data, 22, 30);
        put(&mut data, 24, 28);
        put(&mut data, 28, 6);
        put(&mut data, 30, 30);
        put(&mut data, 518, 0xabcd);
        data
    }

    fn packed() -> Vec<u8> {
        let mut data = vec![0; 32];
        data[..2].copy_from_slice(b"MZ");
        put(&mut data, 4, 1);
        put(&mut data, 8, 2);
        put(&mut data, 20, 16);
        put(&mut data, 22, 2);
        data.extend([
            1, 2, 3, // untouched prefix
            4, 0xfc, 0xff, 0xb1, // fill through offset FFFE
            0x34, 0x12, 0xb8, 1, 0, 0xcd, 0x20, 7, 0, 0xb2, // literal across 64 KiB
            5, 10, 0, 0xb0,
        ]);
        data.resize(64, 0xff);
        // A synthetic stub with no executable unpacker.
        for word in [1u16, 0x1000, 0, 0, 0x1234, 0x1002, 0x1001, 0x4252] {
            data.extend(word.to_le_bytes());
        }
        data.extend(b"Packed file is corrupt");
        data.extend([1, 0, 0xff, 0xff, 1, 0, 2, 0]);
        data.extend([0; 14 * 2]);
        let len = data.len() as u16;
        put(&mut data, 2, len);
        put(&mut data, 64 + 6, len - 64);
        data
    }

    #[test]
    fn rb_alone_does_not_identify_exepack() {
        for ip in [16, 18] {
            let mut data = sample();
            put(&mut data, 6, 0);
            put(&mut data, 20, ip);
            put(&mut data, 22, 1);
            let entry = 32 + 16 + usize::from(ip);
            data[entry - 2..entry + 1].copy_from_slice(b"RB\xc3");
            let exe = parse(&data).unwrap();
            assert_eq!(exe.image.code, data[32..]);
        }
    }

    #[test]
    fn exepack_restores_entry_stack_and_unrelocated_image() {
        let data = packed();
        let exe = parse(&data).unwrap();
        let img = exe.image;
        assert_eq!((img.cs, img.ip), (0x1000, 1));
        assert_eq!((exe.ss, exe.sp), (0x1002, 0x1234));
        assert_eq!(img.relocs, BTreeSet::from([0xffff, 0x10002]));
        assert_eq!(&img.code[..3], &[1, 2, 3]);
        assert!(img.code[3..0xffff].iter().all(|&b| b == 4));
        assert_eq!(&img.code[0xffff..0x10001], &0x1234u16.to_le_bytes());
        assert_eq!(&img.code[0x10006..], &[5; 10]);
        let loaded = crate::reloc::relocate(&img).unwrap();
        assert_eq!(
            &loaded[0xffff..0x10001],
            &(crate::LOAD + 0x1234).to_le_bytes()
        );
        assert_eq!(&loaded[0x10002..0x10004], &(crate::LOAD + 1).to_le_bytes());
        let plan = crate::discover::discover(&img).unwrap();
        assert_eq!(plan.roots, BTreeSet::from([0x10001]));
        assert_eq!(plan.code[&0x10001].bytes, [0xb8, 1, 0]);
        assert_eq!(plan.code[&0x10004].bytes, [0xcd, 0x20]);
    }

    #[test]
    fn rejects_corrupt_exepack_instead_of_decoding_the_stub() {
        for (at, value) in [(0, 16), (2, 0xffff), (6, 0), (12, 0), (16, 0)] {
            let mut data = packed();
            put(&mut data, 64 + at, value);
            assert!(parse(&data).is_err(), "stub field {at}");
        }
        let mut data = packed();
        put(&mut data, 20, 18);
        put(&mut data, 64 + 16, 0x4252);
        assert!(matches!(parse(&data), Err(e) if e.contains("18-byte header")));
    }

    fn append_overlay(data: &mut Vec<u8>, number: u16) {
        let start = data.len().next_multiple_of(512);
        data.resize(start + 32, 0);
        let header = &mut data[start..];
        header[..2].copy_from_slice(b"MZ");
        put(header, 2, 36);
        put(header, 4, 1);
        put(header, 6, 1);
        put(header, 8, 2);
        put(header, 22, 0x1000); // resident entry is outside the overlay
        put(header, 24, 28);
        put(header, 26, number);
        put(header, 28, 1);
        put(header, 30, 0x100);
        data.extend([0xb8, number as u8, 0, 0xcb]);
    }

    #[test]
    fn link_overlays_use_original_page_boundaries_and_local_fixups() {
        let mut data = packed();
        append_overlay(&mut data, 1);
        append_overlay(&mut data, 255);
        let exe = parse(&data).unwrap();
        assert_eq!(exe.image.code.len(), 0x10010);
        assert_eq!(exe.image.relocs, BTreeSet::from([0xffff, 0x10002]));
        assert_eq!(exe.overlays.len(), 2);
        for (page, number) in [(1, 1), (2, 255)] {
            let part = &exe.overlays[&number];
            assert_eq!(part.frame, Some(0x100));
            assert_eq!(part.relocs, BTreeSet::from([1]));
            assert_eq!(part.code, &data[page * 512 + 32..page * 512 + 36]);
        }
    }

    #[test]
    fn rejects_bad_numbered_overlays_but_leaves_other_trailers_alone() {
        let mut data = packed();
        append_overlay(&mut data, 0);
        assert!(parse(&data).unwrap().overlays.is_empty());
        put(&mut data, 512 + 26, 1);
        for (at, value) in [(4, 0), (6, 2), (26, 256), (28, 3), (30, 0xffff)] {
            let mut bad = data.clone();
            put(&mut bad, 512 + at, value);
            assert!(parse(&bad).is_err(), "overlay field {at}");
        }
        append_overlay(&mut data, 1);
        assert!(parse(&data).is_err()); // duplicate number
        put(&mut data, 1024 + 26, 2);
        for end in 1026..data.len() {
            assert!(parse(&data[..end]).is_err(), "truncated at {end}");
        }
    }

    #[test]
    fn link_calls_keep_distinct_modules_at_the_same_address() {
        let mut data = sample();
        put(&mut data, 20, 0);
        put(&mut data, 22, 0);
        data[32..43].copy_from_slice(&[0xcd, 0x3f, 1, 3, 0, 0xcd, 0x3f, 2, 3, 0, 0xc3]);
        append_overlay(&mut data, 1);
        append_overlay(&mut data, 2);
        let error = |data: &[u8]| crate::discover::executable(&parse(data).unwrap()).unwrap_err();
        let exe = parse(&data).unwrap();
        let mut plan = crate::discover::executable(&exe).unwrap();
        let link = plan.link.as_ref().unwrap();
        assert_eq!(link.frame, 0x100);
        assert_eq!(plan.code[&0].targets, [link.modules[&1].start + 3]);
        assert_eq!(plan.code[&5].targets, [link.modules[&2].start + 3]);
        assert!(link.modules[&1].end <= link.modules[&2].start);
        let image = crate::overlays::combined(&exe, link);
        crate::seam::analyze(&image, &mut plan).unwrap();
        crate::verify::executable(&exe, &image, &plan).unwrap();
        plan.code.get_mut(&0).unwrap().targets[0] += 1;
        assert!(crate::verify::executable(&exe, &image, &plan).is_err());
        data[40] = 4;
        assert!(error(&data).contains("outside LINK overlay 2"));
        data[39] = 3;
        assert!(error(&data).contains("missing LINK overlay 3"));
        put(&mut data, 28, 3);
        put(&mut data, 30, 0);
        assert!(error(&data).contains("relocated LINK overlay call"));
    }

    #[test]
    fn nested_link_calls_follow_near_edges_and_stop_at_cycles() {
        let mut data = sample();
        put(&mut data, 20, 0);
        put(&mut data, 22, 0);
        data[32..38].copy_from_slice(&[0xcd, 0x3f, 1, 0, 0, 0xc3]);
        for (number, target) in [(1, 2), (2, 1)] {
            append_overlay(&mut data, number);
            let start = data.len() - 36;
            put(&mut data, start + 2, 44);
            // CALL 4; RETF; INT 3Fh target:0000; RET; relocated data word.
            put(&mut data, start + 28, 10);
            data[start + 32..].copy_from_slice(&[0xe8, 1, 0, 0xcb]);
            data.extend([0xcd, 0x3f, target, 0, 0, 0xc3, 0, 0]);
        }
        let error = |data: &[u8]| crate::discover::executable(&parse(data).unwrap()).unwrap_err();
        let exe = parse(&data).unwrap();
        let mut plan = crate::discover::executable(&exe).unwrap();
        let link = plan.link.as_ref().unwrap();
        let (a, b) = (link.modules[&1].start, link.modules[&2].start);
        assert_eq!(plan.code[&(a + 4)].targets, [b]);
        assert_eq!(plan.code[&(b + 4)].targets, [a]);
        assert!(plan.roots.contains(&(b + 9)));
        let image = crate::overlays::combined(&exe, link);
        crate::seam::analyze(&image, &mut plan).unwrap();
        crate::verify::executable(&exe, &image, &plan).unwrap();
        let last = data.len() - 6;
        data[last] = 3;
        assert!(error(&data).contains("LINK overlay 2: INT 3Fh at 0x4 references missing"));
    }

    #[test]
    fn resident_cs_store_cannot_patch_the_shared_overlay_window() {
        let mut data = sample();
        put(&mut data, 20, 0);
        put(&mut data, 22, 0);
        data[32..42].copy_from_slice(&[0x2e, 0xa3, 2, 1, 0xcd, 0x3f, 1, 3, 0, 0xc3]);
        append_overlay(&mut data, 1);
        let frame = data.len() - 6;
        put(&mut data, frame, 0x10); // window starts at 0:0100
        let exe = parse(&data).unwrap();
        let mut plan = crate::discover::executable(&exe).unwrap();
        let image = crate::overlays::combined(&exe, plan.link.as_ref().unwrap());
        crate::seam::analyze(&image, &mut plan).unwrap();
        assert!(crate::verify::executable(&exe, &image, &plan)
            .unwrap_err()
            .contains("dynamic code"));
    }

    #[test]
    fn overlay_far_call_reaches_resident_code_and_another_module() {
        let mut data = sample();
        put(&mut data, 20, 0);
        put(&mut data, 22, 0);
        data[32..38].copy_from_slice(&[0xcd, 0x3f, 1, 0, 0, 0xc3]);
        data[64..70].copy_from_slice(&[0xcd, 0x3f, 2, 3, 0, 0xcb]);
        append_overlay(&mut data, 1);
        let start = data.len() - 36;
        put(&mut data, start + 2, 38);
        put(&mut data, start + 28, 3);
        data.truncate(start + 32);
        data.extend([0x9a, 0x20, 0, 0, 0, 0xcb]);
        append_overlay(&mut data, 2);
        let second = data.len() - 36;
        put(&mut data, second + 6, 0); // inherits the shared frame
        let exe = parse(&data).unwrap();
        let mut plan = crate::discover::executable(&exe).unwrap();
        let link = plan.link.as_ref().unwrap();
        assert!(plan.roots.contains(&0x20));
        assert_eq!(plan.code[&link.modules[&1].start].targets, [0x20]);
        assert_eq!(plan.code[&0x20].targets, [link.modules[&2].start + 3]);
        let image = crate::overlays::combined(&exe, link);
        crate::seam::analyze(&image, &mut plan).unwrap();
        crate::verify::executable(&exe, &image, &plan).unwrap();
        plan.indirect.insert(0x20, BTreeSet::from([0]));
        assert!(crate::verify::executable(&exe, &image, &plan)
            .unwrap_err()
            .contains("invalid indirect"));

        let error = |data: &[u8]| crate::discover::executable(&parse(data).unwrap()).unwrap_err();
        put(&mut data, start + 30, 0x9000);
        assert!(error(&data).contains("conventional memory"));
        put(&mut data, start + 30, 2);
        assert!(error(&data).contains("overlaps resident"));
        put(&mut data, start + 6, 0);
        assert!(error(&data).contains("one shared relocation frame"));
        put(&mut data, second + 6, 1);
        assert!(error(&data).contains("unrelocated far transfer"));
    }

    #[test]
    fn keeps_last_word_and_excludes_trailing_data() {
        let mut data = sample();
        data.extend_from_slice(b"trailer");
        let image = parse(&data).unwrap().image;
        assert_eq!((image.cs, image.ip), (30, 7));
        assert_eq!(image.code, data[32..520]);
        assert_eq!(image.relocs, BTreeSet::from([486]));
    }

    #[test]
    fn full_page_without_relocations() {
        let mut data = sample();
        for (at, value) in [(2, 0), (4, 1), (6, 0), (22, 0), (24, 0)] {
            put(&mut data, at, value);
        }
        let image = parse(&data).unwrap().image;
        assert_eq!(image.code, data[32..512]);
        assert!(image.relocs.is_empty());
    }

    #[test]
    fn page_count_includes_the_header_and_uses_the_full_word() {
        let mut data = sample();
        data.resize(0x800 * 512, 0);
        put(&mut data, 4, 0x800);
        put(&mut data, 2, 0);
        put(&mut data, 8, 0xf000);
        put(&mut data, 6, 0);
        assert_eq!(parse(&data).unwrap().image.code.len(), 65536);
    }

    #[test]
    fn rejects_truncation_and_invalid_ranges() {
        let data = sample();
        for len in 0..data.len() {
            assert!(parse(&data[..len]).is_err());
        }
        for (at, value) in [
            (0, 0),
            (2, 512),
            (4, 0),
            (8, 1),
            (8, 33),
            (20, 8),
            (24, 26),
            (6, u16::MAX),
            (28, 7),
            (30, u16::MAX),
        ] {
            let mut bad = data.clone();
            put(&mut bad, at, value);
            assert!(parse(&bad).is_err(), "field {at} = {value}");
        }
    }
}
