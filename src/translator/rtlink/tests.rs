use super::*;
use crate::mz;

const HEADER: usize = 0x80;
const CS: u16 = 0x20;
const BASE: usize = CS as usize * 16;
const M: usize = HEADER + BASE;
const DISK: usize = HEADER + 0x1000;
const NAME: usize = TABLE + 5 * STRIDE + 2;
const GATE: usize = NAME + 0x80;

fn put(data: &mut [u8], at: usize, n: u16) {
    data[at..at + 2].copy_from_slice(&n.to_le_bytes());
}

// Two overlays with identical entry CS:IP, a dependency, an overlay that
// partially overlaps that dependency, and a short startup data section.
fn sample() -> Vec<u8> {
    let mut file = vec![0; DISK + 4 * 48 + 19];
    file[..2].copy_from_slice(b"MZ");
    for (at, n) in [
        (2, HEADER - 3),
        (4, 9),
        (8, HEADER / 16),
        (20, 0x678),
        (22, CS as usize),
        (24, 28),
        (M + 0x683, CS as usize),
        (M + 0x70a, GATE + 30),
        (M + 0x70c, CS as usize),
        (M + 0xafb, COUNT),
        (M + 0xafd, TABLE),
        (M + 0xaff, STRIDE),
        (M + COUNT, 5),
    ] {
        put(&mut file, at, n as u16);
    }
    file[HEADER..HEADER + 6].copy_from_slice(&[0x9a, 0, 0, 0, 1, 0xcb]);
    file[M + 0x558] = 0xc3;
    file[M + 0x678] = 0xcb;
    file[M + 0x682] = 0xbb;
    file[M + 0x6bc] = 0xea;
    file[M + 0x709] = 0x9a;
    file[M + 0xaee] = 1;
    let tag = b".RTLink(R)/Plus";
    file[M + 0xd00..M + 0xd00 + tag.len()].copy_from_slice(tag);
    let mut relocs = vec![3, BASE + 0x683, BASE + 0x6bf, BASE + 0x70c];
    let slots = [0x100, 0x100, 0x102, 0x103, 0x105];
    for (i, &seg) in slots.iter().enumerate() {
        let at = M + TABLE + i * STRIDE;
        let table = DISK + i * 48;
        relocs.push(at - HEADER);
        for (off, value) in [
            (0, seg),
            (2, NAME as u16),
            (4, (table / 16) as u16),
            (8, 2),
            (10, 1),
            (12, if i == 1 { 2 } else { u16::MAX }),
            (14, i as u16 + 2),
            (16, if i == 4 { 1 } else { 2 }),
        ] {
            put(&mut file, at + off, value);
        }
        file[at + 7] = if i == 4 { STARTUP } else { 4 };
        put(&mut file, table, 1);
        put(&mut file, table + 2, seg);
        file[table + 16] = 0xb8 + i as u8; // MOV reg, relocated segment
        put(&mut file, table + 17, u16::MAX - i as u16);
        if i != 4 {
            file[table + 19] = 0xcb;
        }
    }
    for (n, index) in [0, 1, 3].into_iter().enumerate() {
        let ip = GATE + n * 10;
        let at = M + ip;
        file[at] = 0xe8;
        put(&mut file, at + 1, 0x558u16.wrapping_sub(ip as u16 + 3));
        file[at + 3] = 0xea;
        put(&mut file, at + 6, slots[index]);
        put(&mut file, at + 8, index as u16);
        relocs.push(at + 6 - HEADER);
    }
    put(&mut file, 6, relocs.len() as u16);
    for (i, r) in relocs.into_iter().enumerate() {
        put(&mut file, 28 + i * 4, r as u16);
    }
    file
}

#[test]
fn selected_section_owns_code_and_fixups() {
    let file = sample();
    let image = mz::parse(&file).unwrap().image;
    let loaded = reloc::relocate(&image).unwrap();
    let m = Manager::parse(&file, &image).unwrap().unwrap();
    let mut mem = m.startup(&loaded).unwrap();
    assert_eq!(word(&mem, BASE + 0x982), PSP);
    assert_eq!(word(&mem, 0x1051), LOAD - 5);
    assert_eq!(&mem[0x1053..0x1070], &[0; 29]);
    assert!(m.sections[4].loaded(&mem));
    assert_eq!(m.active(&mem, (0x100, 0)), None);
    let first = m.enter(&mut mem, (CS, GATE as u16)).unwrap();
    assert_eq!(word(&mem, 0x1001), LOAD - 1);
    let second = m.enter(&mut mem, (CS, GATE as u16 + 10)).unwrap();
    assert_eq!(first.addr, second.addr);
    assert_ne!(first.section, second.section);
    assert_eq!(mem[0x1000], 0xb9);
    assert_eq!(word(&mem, 0x1001), LOAD - 2);
    assert!(!m.sections[0].loaded(&mem));
    assert!(m.sections[2].loaded(&mem));
    assert_eq!(word(&mem, 0x1021), LOAD - 3);
    m.enter(&mut mem, (CS, GATE as u16 + 20)).unwrap();
    assert!(!m.sections[2].loaded(&mem));
    assert!(m.sections[1].loaded(&mem));
    mem[0x1008] = 7;
    m.enter(&mut mem, (CS, GATE as u16 + 10)).unwrap();
    assert!(m.sections[2].loaded(&mem));
    assert!(!m.sections[3].loaded(&mem));
    assert_eq!(mem[0x1008], 7);
    assert_eq!(word(&mem, 0x1001), LOAD - 2);
}

#[test]
fn recognition_requires_the_resident_layout() {
    for at in [20, M + 0xafb, M + 0xafd, M + 0xaff, M + 0xd00] {
        let mut file = sample();
        file[at] ^= 1;
        file.extend_from_slice(b".RTLink(R)/Plus");
        let img = mz::parse(&file).unwrap().image;
        assert!(Manager::parse(&file, &img).unwrap().is_none());
    }
}

fn mapped(file: &[u8]) -> (Image, Manager, Plan) {
    let mut image = mz::parse(file).unwrap().image;
    let loaded = reloc::relocate(&image).unwrap();
    let m = prepare(file, &mut image, &loaded).unwrap().unwrap();
    assert_eq!(loaded.len(), 0xffd);
    let mut plan = m.discover(&image).unwrap();
    crate::seam::analyze(&image, &mut plan).unwrap();
    (image, m, plan)
}

#[test]
fn resident_audio_callback_requires_a_matching_prologue() {
    let mut file = sample();
    file[M + 0x678..M + 0x67e].copy_from_slice(&[0x0e, 0xb8, 0x00, 0x04, 0x50, 0xcb]);
    let handler = [0xfc, 0x50, 0x53, 0x51, 0x52, 0x57, 0x56, 0x1e, 6, 0xcf];
    file[M + 0x400..M + 0x400 + handler.len()].copy_from_slice(&handler);
    let (_, _, plan) = mapped(&file);
    assert!(plan.irq && plan.roots.contains(&(BASE + 0x400)));
    file[M + 0x400] = 0xcb;
    assert!(!mapped(&file).2.roots.contains(&(BASE + 0x400)));
}

#[test]
fn mapped_verification_preserves_both_owners_and_gate_selection() {
    let (image, m, mut plan) = mapped(&sample());
    let verify = |p: &Plan| crate::verify::verify_plan(&image, p, m.discover(&image).unwrap());
    verify(&plan).unwrap();
    let gate = BASE + GATE + 3;
    let a = m.sections[0].key;
    let b = m.sections[1].key;
    assert_eq!(plan.overlays.len(), 4);
    assert_eq!(plan.code[&0].targets, [a, b]);
    assert_eq!(plan.code[&gate].targets, [a]);
    assert_eq!(plan.code[&(gate + 10)].targets, [b]);
    assert_ne!(plan.code[&a].bytes, plan.code[&b].bytes);
    for (key, addend) in [(a, 1), (b, 2)] {
        let patched = reloc::patch(&image, &plan.code[&key]).unwrap();
        assert_eq!(patched.ops[1], Op::Imm(i64::from(LOAD - addend)));
    }

    let mut stale = plan.clone();
    stale.code.get_mut(&gate).unwrap().targets = vec![b];
    assert!(verify(&stale)
        .unwrap_err()
        .contains("invalid direct target"));
    let mut stale = plan.clone();
    stale.overlays[0].flags = stale.overlays[1].flags;
    assert!(verify(&stale)
        .unwrap_err()
        .contains("invalid overlay mapping"));
    let mut stale = plan.clone();
    stale.guarded.insert(gate, false);
    assert!(verify(&stale)
        .unwrap_err()
        .contains("invalid overlay mapping"));
    let mut stale = plan.clone();
    stale.roots.remove(&(gate - 3));
    assert!(verify(&stale)
        .unwrap_err()
        .contains("invalid overlay graph"));
    plan.indirect.insert(gate, BTreeSet::from([a]));
    assert!(verify(&plan).unwrap_err().contains("invalid overlay graph"));
}

#[test]
fn far_pointer_table_is_relative_to_its_own_bank() {
    let mut file = sample();
    for i in 0..2 {
        let table = DISK + i * 48;
        put(&mut file, M + TABLE + i * STRIDE + 10, 2);
        put(&mut file, table + 4, 18);
        put(&mut file, table + 6, 0x100);
        let body = table + 16;
        // JMP FAR CS:[10h]. Same CS:IP, different pointers and destinations.
        file[body + 3..body + 8].copy_from_slice(&[0x2e, 0xff, 0x2e, 16, 0]);
        put(&mut file, body + 16, (10 + i) as u16);
        put(&mut file, body + 18, 0x100);
        file[body + 10 + i] = 0xcb;
    }
    let (image, m, plan) = mapped(&file);
    crate::verify::verify_plan(&image, &plan, m.discover(&image).unwrap()).unwrap();
    for (i, section) in m.sections[..2].iter().enumerate() {
        let key = section.key;
        assert_eq!(plan.indirect[&(key + 3)], BTreeSet::from([key + 10 + i]));
        assert_eq!(plan.cs_at[&(key + 3)], BTreeSet::from([0x100]));
    }
}

#[test]
fn saved_far_return_keeps_the_callers_bank() {
    let mut file = sample();
    let table = DISK + 48;
    put(&mut file, M + TABLE + STRIDE + 10, 2);
    put(&mut file, table + 4, 6);
    put(&mut file, table + 6, 0x100);
    let body = table + 16;
    // CALL FAR 0100:0010; RETF. The callee saves both return words in DS.
    file[body + 3..body + 9].copy_from_slice(&[0x9a, 16, 0, 0, 1, 0xcb]);
    file[body + 16..body + 28].copy_from_slice(&[
        0x8f, 6, 0x10, 0x20, 0x8f, 6, 0x12, 0x20, 0xff, 0x2e, 0x10, 0x20,
    ]);
    let (image, m, plan) = mapped(&file);
    crate::verify::verify_plan(&image, &plan, m.discover(&image).unwrap()).unwrap();
    let key = m.sections[1].key;
    assert_eq!(plan.indirect[&(key + 24)], BTreeSet::from([key + 8]));
}

#[test]
fn cs_store_cannot_overlap_code_in_another_bank() {
    let mut file = sample();
    let first = DISK + 16;
    let second = first + 48;
    // MOV byte CS:[10h],90h; RETF in one bank, JMP 10h; ... RETF in the other.
    file[first + 3..first + 10].copy_from_slice(&[0x2e, 0xc6, 6, 16, 0, 0x90, 0xcb]);
    file[second + 3..second + 5].copy_from_slice(&[0xeb, 11]);
    file[second + 16] = 0xcb;
    let (image, m, plan) = mapped(&file);
    assert!(
        crate::verify::verify_plan(&image, &plan, m.discover(&image).unwrap())
            .unwrap_err()
            .contains("dynamic code")
    );
}

#[test]
fn mapped_discovery_stops_at_section_end_and_unresolved_indirects() {
    for body in [&[0x90; 32][..], &[0xff, 0xe0][..]] {
        let mut file = sample();
        file[DISK + 16..DISK + 16 + body.len()].copy_from_slice(body);
        let mut image = mz::parse(&file).unwrap().image;
        let loaded = reloc::relocate(&image).unwrap();
        let m = prepare(&file, &mut image, &loaded).unwrap().unwrap();
        let error = m
            .discover(&image)
            .and_then(|mut plan| {
                crate::seam::analyze(&image, &mut plan)?;
                crate::verify::verify_plan(&image, &plan, m.discover(&image).unwrap())
            })
            .unwrap_err();
        assert!(
            error.contains(if body.len() == 32 {
                "invalid instruction"
            } else {
                "unresolved indirect"
            }),
            "{error}"
        );
    }
}

#[test]
fn rejects_malformed_directory_gate_or_fixup() {
    let d = M + TABLE;
    let g = M + GATE;
    for (at, value, why) in [
        (M + COUNT, 0xffff, "directory"),
        (M + 0x6bf, 0xffff, "entry"),
        (M + 0x70a, 0xffff, "gate table"),
        (d, 0x20, "memory range"),
        (d, 0xffff, "memory range"),
        (d + 2, 0, "descriptor"),
        (d + 4, 0, "file range"),
        (d + 6, 0x0200, "descriptor"),
        (d + 8, 0, "memory range"),
        (d + 12, 0, "cyclic"),
        (d + 12, 1, "overlapping dependency"),
        (d + 12, 5, "invalid dependency"),
        (d + 14, 42, "descriptor"),
        (d + 16, 3, "file range"),
        (d + 16, 1, "file range"),
        (DISK, 31, "relocation outside"),
        (DISK + 2, 0xff, "relocation outside"),
        (g, 0, "invalid gate"),
        (g + 1, 0, "invalid gate"),
        (g + 3, 0, "invalid gate"),
        (g + 4, 32, "invalid gate"),
        (g + 8, 5, "invalid gate"),
    ] {
        let mut file = sample();
        put(&mut file, at, value);
        let img = mz::parse(&file).unwrap().image;
        let error = Manager::parse(&file, &img).err().unwrap();
        assert!(error.contains(why), "{at:#x}: {error}");
    }
    let mut file = sample();
    put(&mut file, d + 10, 2);
    put(&mut file, DISK + 4, 2);
    put(&mut file, DISK + 6, 0x100);
    let img = mz::parse(&file).unwrap().image;
    assert!(Manager::parse(&file, &img)
        .err()
        .unwrap()
        .contains("overlapping relocations"));
    let file = sample();
    let img = mz::parse(&file).unwrap().image;
    for len in DISK - 3..file.len() - 2 {
        assert!(Manager::parse(&file[..len], &img).is_err(), "{len}");
    }
}

fn crc32(bytes: &[u8]) -> u32 {
    let mut crc = !0u32;
    for &byte in bytes {
        crc ^= u32::from(byte);
        for _ in 0..8 {
            crc = (crc >> 1) ^ (0xedb88320 & 0u32.wrapping_sub(crc & 1));
        }
    }
    !crc
}

// Keep local installation access explicitly restricted to test builds.
#[cfg(test)]
#[test]
#[ignore = "requires a local English release in corpus/ext/POP2/bin or POP2_DIR"]
fn installed_overlays() {
    let dir = std::env::var_os("POP2_DIR")
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| "corpus/ext/POP2/bin".into());
    let path = std::path::Path::new(&dir).join("PRINCE.EXE");
    if !path.exists() {
        eprintln!("skipping optional RTLink test (missing {})", path.display());
        return;
    }
    let file = std::fs::read(path).unwrap();
    let img = mz::parse(&file).unwrap().image;
    let m = Manager::parse(&file, &img).unwrap().unwrap();
    let mut memory = m.startup(&reloc::relocate(&img).unwrap()).unwrap();
    // CRCs of the startup data and the four code ranges in DOS load order,
    // with all fixups applied at stado's LOAD.
    let expected = match file.len() {
        290415 => [0x8546a69c, 0x0ac800df, 0x5f18547c, 0x051ef72e, 0xd9bfaa0c],
        292865 => [0x6d7c82e8, 0xf263b924, 0x6a11299e, 0xf87d7131, 0x8025bd5b],
        259583 => {
            // Exact output of the DOS decompressor before paragraph padding.
            let crc = [
                0x0c57b61b, 0xb1cf6dfd, 0x8901d0de, 0x6f009bb1, 0x54865420, 0x90b1ef73, 0x7fd644d0,
                0xcb4b8769, 0x86cc7faa, 0xb5d82ee2, 0x4b3451f1, 0xd3505304, 0xdaeeb337, 0xe2d5f7c1,
            ];
            for (i, checksum) in crc.into_iter().enumerate() {
                assert_eq!(crc32(&m.sections[i].bytes), checksum, "overlay {}", i + 2);
            }
            [0xab2777f4, 0xa05c1705, 0x3c62a53d, 0xaf26706c, 0x0a02d064]
        }
        _ => panic!("unknown release"),
    };
    for (id, checksum) in [17, 2, 3, 4, 12].into_iter().zip(expected) {
        let section = &m.sections[id - 2];
        if id != 17 {
            let (&gate, _) = m
                .gates
                .iter()
                .find(|(_, site)| site.section == Some(id - 2))
                .unwrap();
            m.enter(&mut memory, gate).unwrap();
        }
        assert!(section.loaded(&memory));
        assert_eq!(
            crc32(&memory[section.slot.clone()]),
            checksum,
            "overlay {id}"
        );
    }
}
