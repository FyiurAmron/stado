use super::*;
use std::collections::BTreeSet;

const BW: usize = 0x70;
const INNER: usize = 0x110;
const LE: usize = INNER + 0x80;
const OBJECTS: usize = LE + HEADER_SIZE;
const MAP: usize = OBJECTS + 3 * 24;
const INDEX: usize = MAP + 4 * 4;
const RECORDS: usize = INDEX + 5 * 4;
const DATA: usize = INNER + 0x400;

fn put(data: &mut [u8], at: usize, value: u32) {
    data[at..at + 4].copy_from_slice(&value.to_le_bytes());
}

fn sample() -> Vec<u8> {
    let mut data = vec![0; DATA + 2 * PAGE_SIZE + 6];
    for at in [0, INNER] {
        data[at..at + 2].copy_from_slice(b"MZ");
        data[at + 2] = BW as u8;
        data[at + 4] = 1;
        data[at + 8] = 4;
        data[at + 24] = 0x40;
        data[at + 64] = 0xc3;
    }
    data[65..71].copy_from_slice(b"DOS/4G");
    data[BW..BW + 2].copy_from_slice(b"BW");
    put(&mut data, BW + 0x1c, INNER as u32);
    put(&mut data, INNER + 0x3c, (LE - INNER) as u32);
    data[LE..LE + 2].copy_from_slice(b"LE");
    data[LE + 8] = 2;
    for (field, value) in [
        (0x14, 4),
        (0x18, 1),
        (0x1c, 0xffd),
        (0x20, 3),
        (0x24, 0x10100),
        (0x28, PAGE_SIZE),
        (0x2c, 6),
        (0x30, RECORDS + 40 - INDEX),
        (0x38, INDEX - OBJECTS),
        (0x40, OBJECTS - LE),
        (0x44, 3),
        (0x48, MAP - LE),
        (0x68, INDEX - LE),
        (0x6c, RECORDS - LE),
        (0x70, RECORDS + 40 - LE),
        (0x80, DATA - INNER),
    ] {
        put(&mut data, LE + field, value as u32);
    }
    for (i, row) in [
        [0x1010, 0x13000, BIG | EXECUTE, 1, 2],
        [8, 0x42000, EXECUTE, 3, 1],
        [0x10100, 0xb0000, BIG | WRITE, 4, 1],
    ]
    .iter()
    .enumerate()
    {
        for (j, &field) in row.iter().enumerate() {
            put(&mut data, OBJECTS + i * 24 + j * 4, field);
        }
    }
    // Code pages are reversed on disk. A six-byte stub and a zero page follow.
    for (entry, number) in data[MAP..INDEX].chunks_exact_mut(4).zip([2, 1, 3, 0]) {
        entry[2] = number;
        if number == 0 {
            entry[3] = 3; // zero-filled page
        }
    }
    for (i, value) in [0, 16, 25, 32, 40].into_iter().enumerate() {
        put(&mut data, INDEX + i * 4, value);
    }
    data[RECORDS..RECORDS + 40].copy_from_slice(&[
        7, 0, 10, 0, 1, 16, 0, // narrow target, dword source
        7, 0x10, 0xfe, 0x0f, 3, 0, 1, 1, 0, // crossing dword
        7, 0x10, 0xfe, 0xff, 3, 0, 1, 1, 0, // same field at -2
        5, 0, 1, 0, 2, 5, 0, // word source
        7, 0x40, 2, 0, 2, 0, 8, 0, // wide object number, end label
    ]);
    let first = DATA + PAGE_SIZE;
    data[first..first + 8].copy_from_slice(&[0x75, 2, 0xc3, 0x90, 0xff, 0xd3, 0xff, 0xe0]);
    data[first + 0xffd] = 0xb8; // MOV EAX, imm32 straddles the two code pages
    data[DATA + 2] = 0xe8; // CALL object 1 offset 0; INT 31h; IRETD
    put(&mut data, DATA + 3, (-0x1007_i32) as u32);
    data[DATA + 7..DATA + 10].copy_from_slice(&[0xcd, 0x31, 0xcf]);
    data[first + PAGE_SIZE..].fill(0xaa);
    data
}

#[test]
fn handler_requires_four_distinct_data_segments() {
    let decoder = discover::decoder().unwrap();
    let mut entry = [0x60, 0x0f, 0xa8, 0x06, 0x1e, 0x0f, 0xa0];
    assert!(discover::handler(&decoder, &entry));
    assert!(!discover::handler(&decoder, &entry[..6]));
    entry[4] = entry[3];
    assert!(!discover::handler(&decoder, &entry));
}

#[test]
fn maps_pages_and_relocates_by_width_at_preferred_bases() {
    let data = sample();
    for (source, header) in [(&data[..], LE), (&data[INNER..], LE - INNER)] {
        let image = load(source).unwrap().unwrap();
        assert_eq!(image.header, header);
        assert_eq!((image.entry.linear, image.stack.linear), (0x13ffd, 0xc0100));
        assert_eq!((image.records, image.fixups), (5, 4));
        assert_eq!(dword(&image.pages[0].bytes, 10), 0x13010);
        let mut bytes = [0; 9];
        assert_eq!(image.read(&image.objects[0], 0xffd, &mut bytes), 9);
        assert_eq!(bytes[0], 0xb8);
        assert_eq!(dword(&bytes, 1), 0xc0100);
        assert_eq!(bytes[5], 0xe8);
        // A non-64K-aligned base contributes to the low word. Adjacent bytes
        // survive; the short final physical page and the virtual tail are zeroed.
        assert_eq!(image.read(&image.objects[1], 0, &mut bytes), 8);
        assert_eq!(&bytes[..8], &[0xaa, 5, 0x20, 0xaa, 0xaa, 0xaa, 0, 0]);
        assert_eq!(dword(&image.pages[3].bytes, 2), 0x42008);
        assert_eq!(image.read(&image.objects[2], 0x100f7, &mut bytes), 9);
        assert_eq!(bytes, [0; 9]);
    }
    assert_eq!(&data[DATA..DATA + 2], &[0, 0]);
}

#[test]
fn reserves_low_memory_and_rebases_crossing_sources_once() {
    let data = sample();
    let mut image = load(&data).unwrap().unwrap();
    image.reserve_low_memory().unwrap();
    image.reserve_low_memory().unwrap();
    assert_eq!(
        (image.entry.linear, image.stack.linear),
        (0x113ffd, 0x1c0100)
    );
    assert_eq!(image.pointers[&0x113ffe], 0x1c0100);
    let mut bytes = [0; 4];
    image.read(&image.objects[0], 0xffe, &mut bytes);
    assert_eq!(dword(&bytes, 0), 0x1c0100);
    image.read(&image.objects[1], 0, &mut bytes);
    assert_eq!(bytes, [0xaa, 5, 0x20, 0xaa]);
    assert!(image.object_at(0x13ffd).is_none());
    assert_eq!(discover::walk(&image).unwrap().calls, [0x113004]);

    let mut data = sample();
    put(&mut data, OBJECTS + 28, 0xfffff000);
    let mut image = load(&data).unwrap().unwrap();
    assert!(image
        .reserve_low_memory()
        .unwrap_err()
        .contains("exceeds 32 bits"));
}

#[test]
fn rejects_code_in_zero_fill_or_across_a_short_final_page() {
    for (number, offset, message) in [
        (3, 0, "outside mapped"),
        (2, 6, "outside mapped"),
        (2, 5, "cannot decode"),
    ] {
        let mut data = sample();
        put(&mut data, LE + 0x18, number);
        put(&mut data, LE + 0x1c, offset);
        put(&mut data, OBJECTS + 24 + 8, BIG | EXECUTE);
        put(&mut data, OBJECTS + 48 + 8, BIG | EXECUTE | WRITE);
        data[DATA + 2 * PAGE_SIZE + 5] = 0xe8;
        let image = load(&data).unwrap().unwrap();
        assert!(discover::walk(&image).err().unwrap().contains(message));
    }
}

#[test]
fn walks_flat_code_across_pages_and_records_unresolved_transfers() {
    let data = sample();
    let image = load(&data).unwrap().unwrap();
    let walk = discover::walk(&image).unwrap();
    assert_eq!(
        walk.plan.code.keys().copied().collect::<BTreeSet<_>>(),
        BTreeSet::from([0x13ffd, 0x14002, 0x14007, 0x14009, 0x13000, 0x13002, 0x13004, 0x13006])
    );
    assert_eq!(walk.calls, [0x13004]);
    assert_eq!(walk.jumps, [0x13006]);
    assert_eq!(walk.interrupts, BTreeMap::from([(0x31, 1)]));
    let report = image.summary(&walk);
    assert!(report.contains("entry 1:00000ffd (preferred 0x00013ffd)"));
}

#[test]
fn rejects_unknown_direct_targets_and_truncated_instructions() {
    for target in [0x42000_u32, 0xb0000, 0x12fff, 0x14010] {
        let mut data = sample();
        put(&mut data, DATA + 3, target.wrapping_sub(0x14007));
        let image = load(&data).unwrap().unwrap();
        assert!(discover::walk(&image)
            .err()
            .unwrap()
            .contains("outside mapped"));
    }
    let mut data = sample();
    put(&mut data, LE + 0x1c, 0x100f);
    data[DATA + 15] = 0xe8;
    let image = load(&data).unwrap().unwrap();
    assert!(discover::walk(&image)
        .err()
        .unwrap()
        .contains("cannot decode"));
}

#[test]
fn ordinary_mz_overlays_are_not_scanned_for_le_signatures() {
    let mut data = sample();
    data[BW] = 0;
    assert!(load(&data).unwrap().is_none());
    assert_eq!(mz::parse(&data).unwrap().image.code, data[64..BW]);
    data[24] = 28;
    put(&mut data, 0x3c, LE as u32);
    assert!(load(&data).unwrap().is_none());
}

#[test]
fn bw_alone_is_not_an_extender() {
    let mut data = sample();
    data[65..71].fill(0);
    // A full BW -> MZ -> LE chain works even without a vendor string.
    assert!(load(&data).unwrap().is_some());
    for len in [BW + 2, INNER, LE] {
        assert!(load(&data[..len]).unwrap().is_none());
    }
    put(&mut data, BW + 0x1c, 0);
    assert!(load(&data).unwrap().is_none());
}

#[test]
fn rejects_truncation_throughout_the_bound_image() {
    let data = sample();
    assert!(load(&data[..BW]).unwrap().is_none());
    for len in (0..BW).chain(BW + 2..data.len()) {
        assert!(load(&data[..len]).is_err(), "length {len}");
    }
}

#[test]
fn rejects_invalid_headers_object_ranges_and_entry_points() {
    for (at, value, reason) in [
        (BW + 0x1c, 0, "BW"),
        (BW + 0x1c, u32::MAX, "BW"),
        (INNER, 0, "inner MZ"),
        (INNER + 0x3c, 32, "pointer"),
        (LE + 2, 1, "byte order"),
        (LE + 0x14, u32::MAX, "geometry"),
        (LE + 0x18, 0, "entry object"),
        (LE + 0x18, 2, "entry object attributes"),
        (LE + 0x1c, 0x1010, "entry offset"),
        (LE + 0x20, 1, "stack object attributes"),
        (LE + 0x24, 0x10101, "stack offset"),
        (LE + 0x28, 0, "geometry"),
        (LE + 0x2c, 4097, "geometry"),
        (LE + 0x38, u32::MAX, "loader"),
        (LE + 0x40, 4, "loader"),
        (LE + 0x44, u32::MAX, "object table"),
        (LE + 0x48, INDEX as u32 - LE as u32, "page map"),
        (LE + 0x74, 1, "imports"),
        (LE + 0x80, u32::MAX, "data page"),
        (OBJECTS, u32::MAX, "address range"),
        (OBJECTS + 12, 0, "page range"),
        (OBJECTS + 16, 3, "page range"),
        (OBJECTS + 28, 0x14000, "overlapping LE objects"),
        (OBJECTS + 36, 1, "overlapping LE object page"),
        (OBJECTS + 40, 0, "unassigned"),
        (MAP, 0, "physical page"),
        (MAP, 1 << 16, "physical page"),
        (MAP, 1 << 24, "page type"),
    ] {
        let mut data = sample();
        put(&mut data, at, value);
        let err = load(&data).err().unwrap();
        assert!(err.contains(reason), "{at:#x}={value:#x}: {err}");
    }
}

#[test]
fn rejects_invalid_fixup_extents_and_records() {
    for (at, value, reason) in [
        (LE + 0x30, 0, "missing LE fixup"),
        (LE + 0x30, u32::MAX, "fixup section"),
        (LE + 0x6c, 0, "fixup page table"),
        (INDEX, 1, "endpoints"),
        (INDEX + 4, 6, "truncated LE fixup"),
        (INDEX + 8, u32::MAX, "page range"),
        (INDEX + 16, 39, "endpoints"),
        (RECORDS, 0x27, "source type"),
        (RECORDS, 0x407, "target flags"),
        (RECORDS, 0x10000007, "does not touch"),
        (RECORDS, 0xffff0007, "before object"),
        (RECORDS, 0x0ffc0007, "overlapping"),
        (RECORDS + 4, 0x07000000, "target object"),
        (RECORDS + 4, 0x07ffff01, "target offset"),
        (RECORDS + 21, 1, "inconsistent crossing"),
        (RECORDS + 25, 0x00070005, "source outside"),
        (RECORDS + 25, 0xffff0005, "before object"),
    ] {
        let mut data = sample();
        put(&mut data, at, value);
        let err = load(&data).err().unwrap();
        assert!(err.contains(reason), "{at:#x}={value:#x}: {err}");
    }
}
