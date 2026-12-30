use crate::{reloc, Image};
use std::collections::BTreeSet;

const HEADER_LEN: usize = 28;

/// Registers and unrelocated bytes at the program entry, after any unpacking.
pub(crate) struct Executable {
    pub image: Image,
    pub ss: u16,
    pub sp: u16,
}

struct Module<'a> {
    code: &'a [u8],
    table: &'a [u8],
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
    })
}

pub fn parse(data: &[u8]) -> Result<Executable, String> {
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
