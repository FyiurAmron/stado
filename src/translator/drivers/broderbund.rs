//! Broderbund sound modules load through DOS reads without relocations.
//! Only the single far entry is exported.
use super::*;
pub(crate) fn parse(data: &[u8], image: &mut Image) -> Result<Driver, String> {
    if data.len() < 257
        || data.len() > 65536
        || !matches!(
            &data[0x90..0x9a],
            [0x76, 0x98, 0x34, 0x12, 1 | 2, 0x30, 0x56, 0, 0, 1]
        )
    {
        return Err("unsupported sound driver header".into());
    }
    let size = word(data, 0x9a);
    if size == 0 || 256 + size > data.len() {
        return Err("invalid sound driver extent".into());
    }
    let base = image.code.len().next_multiple_of(16);
    image.code.resize(base, 0);
    image.code.extend_from_slice(data);
    Ok(Driver {
        base,
        file: data.to_vec(),
        header: 0,
        first: 0,
        exports: vec![256],
        relocs: Default::default(),
    })
}

pub(crate) fn attach(plan: &mut Plan, modules: &[Driver]) -> Result<(), String> {
    if modules.is_empty() {
        return Ok(());
    }
    let mut files = BTreeSet::new();
    let mut entries = Vec::new();
    for module in modules {
        let d = &module.file[..256 + word(&module.file, 0x9a)];
        if !files.insert(&d[256..]) {
            return Err("duplicate sound driver".into());
        }
        let image = Image {
            code: d.to_vec(),
            cs: 0,
            ip: 256,
            relocs: Default::default(),
        };
        let mut roots = BTreeSet::from([(0, 256)]);
        let mut part = discover::driver(&image, roots.clone())?;
        for &p in part.code.keys() {
            let Some(w) = d.get(p..p + 8) else { continue };
            if matches!(
                w,
                [0xba, _, _, 0xb8, 8, 0x25, 0xcd, 0x21] | [0xb8, _, _, 0x0e, 0x5a, 0x26, 0x87, 6]
            ) {
                roots.insert((0, word(d, p + 1) as u16));
            }
            if matches!(w, [0xba, _, _, 0xbb, _, _, 0xe8, _]) && p + 9 <= d.len() {
                let target = (p + 9).wrapping_add_signed(word(d, p + 7) as i16 as isize);
                if d.get(target..)
                    .is_some_and(|s| s.starts_with(&[0x9c, 0x53, 0x51, 0x52, 0xfa, 0x32, 0xe4]))
                {
                    roots.insert((0, word(d, p + 1) as u16));
                }
            }
        }
        if roots.len() > 1 {
            part = discover::driver(&image, roots)?;
            part.irq = true;
        }
        if part
            .code
            .values()
            .any(|i| matches!(i.opcode, Opcode::Lcall | Opcode::Ljmp) && i.ops.len() == 2)
        {
            return Err("unsupported immediate far transfer in sound driver".into());
        }
        if part.code.keys().any(|&k| k < 256) {
            return Err("sound driver enters header".into());
        }
        entries.push(module.base + 256);
        overlays::merge(plan, part, module.base, None);
    }
    for (&site, targets) in &mut plan.indirect {
        if site < modules[0].base
            && plan.code[&site].opcode == Opcode::Lcall
            && matches!(plan.code[&site].bytes[..], [0xff, 0x1e, _, _])
        {
            targets.extend(&entries);
        }
    }
    plan.sound_modules = modules.to_vec();
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_the_declared_payload_is_executable() {
        let mut image = Image {
            code: vec![0xcb],
            cs: 0,
            ip: 0,
            relocs: Default::default(),
        };
        let mut data = vec![0; 258];
        data[144..156].copy_from_slice(&[0x76, 0x98, 0x34, 0x12, 1, 0x30, 0x56, 0, 0, 1, 3, 0]);
        assert!(parse(&data, &mut image).is_err());
        data[154] = 1;
        data[256] = 0x90;
        data[257] = 0xcb;
        let bad = parse(&data, &mut image).unwrap();
        assert!(attach(&mut Plan::default(), &[bad]).is_err());
        data[256] = 0xcb;
        let module = parse(&data, &mut image).unwrap();
        let mut plan = Plan::default();
        attach(&mut plan, std::slice::from_ref(&module)).unwrap();
        assert_eq!(plan.roots, BTreeSet::from([module.base + 256]));
        assert!(attach(&mut Plan::default(), &[module.clone(), module]).is_err());
    }
}
