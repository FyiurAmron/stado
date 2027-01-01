//! Offline translation of a DOS program. Only generated C and the
//! native runtime participate in the final executable.

use std::fmt::Write;
use std::fs;
use std::path::Path;

mod alu;
mod branch;
mod data_transfer;
#[cfg(test)]
mod decode;
pub mod discover;
mod drivers;
pub mod emit;
mod exepack;
mod fpu;
mod i386;
mod image;
pub mod indirect;
mod le;
mod linked;
pub mod lower;
pub mod model;
mod msc;
mod mz;
mod operand;
mod overlays;
mod pointers;
pub mod reloc;
mod rtlink;
pub mod seam;
mod vectors;
pub mod verify;
mod vga;
mod x86;

pub use image::{Image, Insn, Op};
pub use linked::generate_linked;
pub use model::*;
pub use x86::{Opcode, Prefixes, Reg, Repeat, Size};

/// Keep instruction discovery in the original address space. The native
/// process receives only the relocated bytes for guest data accesses.
pub fn generate(exe: &Path, out: &Path) -> Result<(), String> {
    generate_with_drivers(exe, &[], out)
}

pub fn generate_with_drivers(
    exe: &Path,
    drivers: &[std::path::PathBuf],
    out: &Path,
) -> Result<(), String> {
    let (exe, data) = read_exe(exe)?;
    if let Some(image) = le::load(&data)? {
        if !drivers.is_empty() {
            return Err("--driver requires a LINK overlay executable".into());
        }
        return image.generate(&exe, out);
    }
    generate_mz(&exe, &data, out, "", drivers).map(|_| ())
}

fn read_exe(exe: &Path) -> Result<(std::path::PathBuf, Vec<u8>), String> {
    let exe = exe
        .canonicalize()
        .map_err(|e| format!("{}: {e}", exe.display()))?;
    let data = fs::read(&exe).map_err(|e| format!("{}: {e}", exe.display()))?;
    Ok((exe, data))
}

fn generate_one(exe: &Path, out: &Path, prefix: &str) -> Result<linked::Metadata, String> {
    let (exe, data) = read_exe(exe)?;
    if le::load(&data)?.is_some() {
        return Err("--join does not support protected-mode LE images".into());
    }
    generate_mz(&exe, &data, out, prefix, &[])
}

fn generate_mz(
    exe: &Path,
    data: &[u8],
    out: &Path,
    prefix: &str,
    paths: &[std::path::PathBuf],
) -> Result<linked::Metadata, String> {
    let mut program = mz::parse(data)?;
    let loaded = reloc::relocate(&program.image)?;
    let manager = if program.overlays.is_empty() {
        rtlink::prepare(data, &mut program.image, &loaded)?
    } else {
        None
    };
    for path in paths {
        let data = fs::read(path).map_err(|e| format!("{}: {e}", path.display()))?;
        let module = if manager.is_some() {
            drivers::broderbund::parse(&data, &mut program.image)
        } else {
            drivers::parse(&data)
        };
        program
            .drivers
            .push(module.map_err(|e| format!("{}: {e}", path.display()))?);
    }
    let mapped = |m: &rtlink::Manager| -> Result<Plan, String> {
        let mut plan = m.discover(&program.image)?;
        drivers::broderbund::attach(&mut plan, &program.drivers)?;
        Ok(plan)
    };
    let mut plan = match &manager {
        Some(m) => mapped(m)?,
        None => discover::executable(&program)?,
    };
    if !paths.is_empty() && plan.link.is_none() && manager.is_none() {
        return Err("--driver requires a LINK overlay executable".into());
    }
    let (ss, sp) = (program.ss, program.sp);
    let image = if let Some(link) = &plan.link {
        overlays::combined(&program, link)
    } else {
        program.image.clone()
    };
    seam::analyze(&image, &mut plan)?;
    if let Some(m) = &manager {
        verify::verify_plan(&image, &plan, mapped(m)?)?;
    } else {
        verify::executable(&program, &image, &plan)?;
    }

    let dir = exe.parent().ok_or("missing compiler directory")?;
    let mut source = image_source(&image, &loaded, ss, sp, dir);
    if manager.is_some() {
        // RTLink reopens the executable in the DOS environment. Check the
        // entire file, including the bytes beyond the resident MZ, at startup.
        let name = linked::dos_name(exe)?;
        let checksum = data.iter().fold(0xcbf29ce484222325u64, |hash, &b| {
            (hash ^ u64::from(b)).wrapping_mul(0x100000001b3)
        });
        source.push_str("#include \"rtlink.h\"\n");
        writeln!(
            source,
            "void tpc_overlay_init(void) {{ dos_executable(\"D:\\\\{name}\", {}, UINT64_C(0x{checksum:016x})); }}",
            data.len()
        )
        .unwrap();
    }
    let (manifest, traps) = manifest(&image, &plan)?;
    fs::create_dir_all(out).map_err(|e| format!("{}: {e}", out.display()))?;
    emit::emit_named(&image, &plan, out, prefix)?;
    for (name, contents) in [("image.c", source), ("manifest.tsv", manifest)] {
        let path = out.join(name);
        fs::write(&path, contents).map_err(|e| format!("{}: {e}", path.display()))?;
    }
    eprintln!(
        "{}: {} instructions, {} roots, {} seams, {} trap sites",
        exe.display(),
        plan.code.len(),
        plan.roots.len(),
        plan.seams.len(),
        traps
    );
    Ok(linked::Metadata {
        file_size: data.len(),
        size: loaded.len(),
        cs: image.cs.wrapping_add(LOAD),
        ip: image.ip,
        ss: ss.wrapping_add(LOAD),
        sp,
    })
}

fn image_source(image: &Image, loaded: &[u8], ss: u16, sp: u16, dir: &Path) -> String {
    let mut c = String::from("#include \"cpu.h\"\n");
    writeln!(
        c,
        "_Static_assert(TPC_LOAD == {LOAD} && TPC_PSP == {PSP}, \"load address mismatch\");"
    )
    .unwrap();
    for (name, value) in [
        ("cs", image.cs.wrapping_add(LOAD)),
        ("ip", image.ip),
        ("ss", ss.wrapping_add(LOAD)),
        ("sp", sp),
    ] {
        writeln!(c, "const uint16_t tpc_{name} = 0x{value:04x};").unwrap();
    }
    append_dir(&mut c, dir);
    c.push_str("const uint8_t tpc_image[] = {\n");
    for row in loaded.chunks(16) {
        for b in row {
            write!(c, "0x{b:02x},").unwrap();
        }
        c.push('\n');
    }
    c.push_str("};\nconst size_t tpc_image_size = sizeof tpc_image;\n");
    c
}

// Preserve arbitrary Linux path bytes without C quoting ambiguities.
fn append_dir(c: &mut String, dir: &Path) {
    c.push_str("const char tpc_dir[] = \"");
    for b in dir.as_os_str().as_encoded_bytes() {
        write!(c, "\\{b:03o}").unwrap();
    }
    c.push_str("\";\n");
}

fn manifest(image: &Image, plan: &Plan) -> Result<(String, usize), String> {
    let mut text = String::from("at\tmnemonic\tkind\ttargets\n");
    let mut traps = 0;
    for (&at, i) in &plan.code {
        let kind = if plan.seams.contains_key(&at) {
            "seam"
        } else if lower::lower(&reloc::patch(image, i)?).is_some() {
            "native"
        } else {
            traps += 1;
            "trap"
        };
        write!(
            text,
            "{at:x}\t{}{}\t{kind}\t",
            i.prefixes.repeat.label(),
            i.opcode
        )
        .unwrap();
        let extra = plan.indirect.get(&at).into_iter().flatten();
        for (index, target) in i.targets.iter().chain(extra).enumerate() {
            if index != 0 {
                text.push(',');
            }
            write!(text, "{target:x}").unwrap();
        }
        text.push('\n');
    }
    Ok((text, traps))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn image_uses_loaded_segments_and_bytes() {
        let image = Image {
            code: vec![0, 0],
            cs: 1,
            ip: 3,
            relocs: Default::default(),
        };
        let c = image_source(&image, &[0x10, 0x10], 2, 0x2000, Path::new("/a\""));
        assert!(c.contains("tpc_cs = 0x1011;"));
        assert!(c.contains("tpc_ip = 0x0003;"));
        assert!(c.contains("tpc_ss = 0x1012;"));
        assert!(c.contains("tpc_sp = 0x2000;"));
        assert!(c.contains("\"\\057\\141\\042\""));
        assert!(c.contains("\n0x10,0x10,\n"));
    }

    #[test]
    #[ignore = "uses the SKUNNY executables"]
    fn borland_corpus() {
        for (name, irq) in [("HELPME", false), ("PIZZA", true), ("GAME", true)] {
            let path = format!("corpus/ext/SKUNNY/bin/{name}.EXE");
            let image = mz::parse(&fs::read(path).unwrap()).unwrap().image;
            let mut plan = discover::discover(&image).unwrap();
            seam::analyze(&image, &mut plan).unwrap();
            verify::verify(&image, &plan).unwrap();
            assert_eq!(plan.irq, irq);
            assert_eq!(
                plan.seams
                    .values()
                    .any(|body| body.starts_with("dos_overlay(")),
                irq
            );
        }
    }

    #[test]
    #[ignore = "uses the SCORCH executable"]
    fn borland_function_pointers() {
        let path = "corpus/ext/SCORCH.15/bin/SCORCH.EXE";
        let image = mz::parse(&fs::read(path).unwrap()).unwrap().image;
        let mut plan = discover::discover(&image).unwrap();
        seam::analyze(&image, &mut plan).unwrap();
        // setvect() installs the keyboard, timer and Ctrl-C handlers.
        assert!(plan.irq);
        for at in [0x15e6, 0x21b96, 0x3b0a0] {
            assert!(plan.roots.contains(&at), "{at:x}");
        }
        for at in [0x371a, 0x21c78] {
            assert!(plan.seams.contains_key(&at), "{at:x}");
        }
        let mut slots = std::collections::BTreeSet::new();
        for (&at, i) in &plan.code {
            if !(i.opcode.is_call() || i.opcode.is_jump())
                || !matches!(i.ops.as_slice(), [Op::Reg(_) | Op::Mem { .. }])
                || plan.seams.contains_key(&at)
                || indirect::empty_crt_call(&image, &plan.code, at)
            {
                continue;
            }
            let Some(targets) = plan.indirect.get(&at) else {
                panic!("{at:x}: {i:?}");
            };
            assert!(targets.iter().all(|t| plan.code.contains_key(t)), "{at:x}");
            if let [0xff, 0x1e, 0x94..=0xbc, 0xeb] = i.bytes.as_slice() {
                slots.insert(i.bytes[2]);
                // Each of the seven graphics drivers has a table of pointers.
                for t in [
                    0x3e2f1, 0x3e3b7, 0x3e3e2, 0x3e40d, 0x3e458, 0x3e4cc, 0x3e507,
                ] {
                    assert!(targets.contains(&t), "{at:x} -> {t:x}");
                }
            }
        }
        assert_eq!(slots.len(), 11);
    }

    #[test]
    #[ignore = "uses the EXCEL executables"]
    fn borland_2_startup() {
        for (name, irq) in [("ex", true), ("register", false), ("upgrade", false)] {
            let path = format!("corpus/ext/EXCEL/bin/{name}.exe");
            let image = mz::parse(&fs::read(path).unwrap()).unwrap().image;
            let mut plan = discover::discover(&image).unwrap();
            seam::analyze(&image, &mut plan).unwrap();
            verify::verify(&image, &plan).unwrap();
            assert_eq!(plan.irq, irq);
            // The startup patches its table walker. Its patches, the start
            // and the patched comparison are seams.
            let (walker, patches) = indirect::borland_walker(&image).unwrap();
            for at in [walker, walker + 15, patches[0], patches[1]] {
                assert!(plan.seams.contains_key(&at), "{name} {at:x}");
            }
            if irq {
                // INT 1Ch and the INT 8 handler that plays speaker samples.
                for at in [0x2939c, 0x2a749] {
                    assert!(plan.roots.contains(&at), "{at:x}");
                }
            }
        }
    }

    #[test]
    fn seam_takes_precedence_over_lowering() {
        let image = Image {
            code: vec![0x90],
            cs: 0,
            ip: 0,
            relocs: Default::default(),
        };
        let mut plan = Plan::default();
        plan.code.insert(
            0,
            Insn {
                at: 0,
                bytes: image.code.clone(),
                opcode: Opcode::Nop,
                prefixes: Prefixes::default(),
                ops: vec![],
                targets: vec![],
                control: false,
                fallthrough: true,
            },
        );
        plan.seams.insert(0, "dos_interrupt(33);".into());
        assert_eq!(
            manifest(&image, &plan).unwrap(),
            ("at\tmnemonic\tkind\ttargets\n0\tnop\tseam\t\n".into(), 0)
        );
    }
}
