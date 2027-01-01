//! Check the static dispatch graph before emitting any translation units.
//! The decoder owns reachability. Check every instruction it retained, including
//! entries discovered through tables that a direct walk from CS:IP would miss.

use crate::{discover, lower, reloc, seam, Image, Insn, Op, Opcode, Plan, Reg};
use std::collections::BTreeMap;
use std::fmt::Write;

#[derive(Default)]
struct Report(BTreeMap<&'static str, (usize, Vec<String>)>);

impl Report {
    fn add(&mut self, kind: &'static str, at: usize, detail: impl std::fmt::Display) {
        let (count, examples) = self.0.entry(kind).or_default();
        *count += 1;
        if examples.len() < 8 {
            examples.push(format!("{at:05X}: {detail}"));
        }
    }

    fn finish(self) -> Result<(), String> {
        if self.0.is_empty() {
            return Ok(());
        }
        let mut msg = String::from("static verification failed (load image offsets):");
        for (kind, (count, examples)) in self.0 {
            write!(msg, "\n{kind} ({count}):").unwrap();
            for example in examples {
                write!(msg, "\n  {example}").unwrap();
            }
        }
        Err(msg)
    }
}

fn writes_cs(i: &Insn, plan: &Plan) -> bool {
    // CS-relative reads are common in switch tables. Reject explicit stores
    // conservatively: the plan has no proof that an indexed store misses code.
    let cs_mem = |op: &Op| {
        let Op::Mem {
            seg: Reg::CS,
            base,
            index,
            disp,
            width,
        } = op
        else {
            return false;
        };
        if *base != Reg::Absent || *index != Reg::Absent {
            return true;
        }
        plan.cs_at.get(&i.at).is_none_or(|segments| {
            segments.iter().any(|&cs| {
                let start = cs * 16 + *disp as u16 as usize;
                let end = start + *width as usize;
                unsafe_cs_store(plan, i.at, start, end)
            })
        })
    };
    match i.opcode {
        Opcode::Xchg => i.ops.iter().any(cs_mem),
        Opcode::Mov
        | Opcode::Pop
        | Opcode::Add
        | Opcode::Adc
        | Opcode::Sub
        | Opcode::Sbb
        | Opcode::And
        | Opcode::Or
        | Opcode::Xor
        | Opcode::Inc
        | Opcode::Dec
        | Opcode::Neg
        | Opcode::Not
        | Opcode::Sal
        | Opcode::Sar
        | Opcode::Shl
        | Opcode::Shr
        | Opcode::Rol
        | Opcode::Ror
        | Opcode::Rcl
        | Opcode::Rcr
        | Opcode::Shld
        | Opcode::Shrd
        | Opcode::Bts
        | Opcode::Btr
        | Opcode::Btc
        | Opcode::Setcc => i.ops.first().is_some_and(cs_mem),
        _ => crate::fpu::stores(i) && i.ops.iter().any(cs_mem),
    }
}

fn unsafe_cs_store(plan: &Plan, at: usize, start: usize, end: usize) -> bool {
    if let Some(module) = plan
        .sound_modules
        .iter()
        .find(|m| (m.base..m.base + m.file.len()).contains(&at))
    {
        return start < module.base
            || end > module.base + module.file.len()
            || overlaps_code(plan, start, end);
    }
    if let Some(resident) = plan.overlays.first() {
        // Any bank sharing the slot could own code at the time of the store.
        let limit = end.min(resident.key);
        return (start < limit && overlaps_code(plan, start, limit))
            || plan.overlays.iter().any(|s| {
                let first = start.max(s.slot);
                let last = end.min(s.slot + s.len);
                first < last && overlaps_code(plan, s.key + first - s.slot, s.key + last - s.slot)
            });
    }
    let Some(link) = &plan.link else {
        return overlaps_code(plan, start, end);
    };
    // A module-local store must stay within its module. Adjacent compiler
    // ranges have no relation to the next bytes in guest memory.
    if at >= link.resident {
        let mut ranges = link.modules.values().cloned().chain(
            link.drivers
                .iter()
                .map(|d| d.base..d.base + d.file.len() - d.header),
        );
        return ranges
            .find(|r| r.contains(&at))
            .is_none_or(|r| start < r.start || end > r.end || overlaps_code(plan, start, end));
    }
    // A resident store can also hit any of the instructions sharing the
    // overlay window. Project its intersecting bytes into each block range.
    let window = usize::from(link.frame) * 16;
    end > link.resident
        || overlaps_code(plan, start, end)
        || link.modules.values().any(|span| {
            let lo = start.max(window);
            let hi = end.min(window + span.len());
            lo < hi && overlaps_code(plan, span.start + lo - window, span.start + hi - window)
        })
}

fn overlaps_code(plan: &Plan, start: usize, end: usize) -> bool {
    plan.code
        .range(start.saturating_sub(14)..end)
        .any(|(&at, insn)| at + insn.bytes.len() > start)
}

fn check_edges(
    image: &Image,
    plan: &Plan,
    expected: &Plan,
    i: &Insn,
    next: usize,
    report: &mut Report,
) {
    let at = i.at;
    let name = i.opcode;
    let call = name.is_call() || discover::link_call(i).is_some();
    let jump = name.is_jump();
    let conditional = name.conditional();
    let returns = name.is_return();

    // CS:IP aliases can give one relative jump two different destinations.
    // Their low words agree, so a displacement check alone misses a lost edge.
    let required = expected
        .code
        .get(&at)
        .map_or(&[][..], |insn| insn.targets.as_slice());
    if required.len() != i.targets.len() || !required.iter().all(|t| i.targets.contains(t)) {
        report.add(
            "invalid direct target",
            at,
            format!("{name} expected {required:X?}, got {:X?}", i.targets),
        );
    }
    for target in &i.targets {
        if !plan.code.contains_key(target) {
            report.add("open direct edge", at, format!("{name} -> {target:05X}"));
        }
    }
    if i.fallthrough {
        if !plan.code.contains_key(&next) {
            report.add("open fallthrough", at, format!("{name} -> {next:05X}"));
        } else if call && !plan.roots.contains(&next) {
            report.add(
                "missing return root",
                at,
                format!("call resumes at {next:05X}"),
            );
        }
    }
    if (jump || returns) && i.fallthrough {
        report.add("unexpected fallthrough", at, name);
    } else if !i.fallthrough
        && !(jump || returns || matches!(name, Opcode::Int | Opcode::Hlt))
        && !(call && expected.code.get(&at).is_some_and(|insn| !insn.fallthrough))
        && !(conditional && expected.guarded.get(&at) == Some(&true))
    {
        report.add("missing continuation", at, name);
    }
    if (call || jump) && matches!(i.ops.as_slice(), [Op::Reg(_) | Op::Mem { .. }]) {
        if !i.control || !i.targets.is_empty() {
            report.add("invalid indirect transfer", at, name);
        }
        if plan
            .indirect
            .get(&at)
            .is_none_or(|targets| targets.is_empty())
            && !expected.seams.contains_key(&at)
            && !(expected.overlays.is_empty()
                && (crate::indirect::empty_crt_call(image, &expected.code, at)
                    || crate::msc::empty_hook(image, expected, i)))
        {
            report.add("unresolved indirect", at, format!("{name} {:?}", i.ops));
        }
    } else if (call || jump || conditional)
        && required.is_empty()
        && !(conditional && expected.guarded.get(&at) == Some(&false))
    {
        report.add("missing direct target", at, name);
    }
}

pub fn verify(image: &Image, plan: &Plan) -> Result<(), String> {
    verify_plan(image, plan, discover::discover(image)?)
}

pub(crate) fn executable(
    exe: &crate::mz::Executable,
    image: &Image,
    plan: &Plan,
) -> Result<(), String> {
    verify_plan(image, plan, discover::executable(exe)?)
}

pub(crate) fn verify_plan(image: &Image, plan: &Plan, mut expected: Plan) -> Result<(), String> {
    let mut report = Report::default();
    // Replay discovery with the original segment contexts, independently of
    // any edits to the graph being checked.
    if plan.link != expected.link {
        return Err("LINK overlay layout differs from discovery".into());
    }
    if plan.link.is_some() {
        if plan.cs_at != expected.cs_at || !plan.code.keys().eq(expected.code.keys()) {
            return Err("LINK instruction set or CS contexts differ from discovery".into());
        }
        for &root in expected.roots.symmetric_difference(&plan.roots) {
            report.add("invalid dispatch root", root, "differs from discovery");
        }
        if expected.indirect != plan.indirect {
            return Err("invalid indirect targets: LINK graph differs from discovery".into());
        }
    }
    seam::analyze(image, &mut expected)?;
    if plan.mouse != expected.mouse {
        return Err("mouse handlers differ from discovery".into());
    }
    for &handler in &plan.mouse {
        let at = discover::linear(handler);
        if !plan.roots.contains(&at) {
            report.add("missing mouse callback root", at, "INT 33h");
        }
    }
    if plan.overlays != expected.overlays
        || plan.guarded != expected.guarded
        || plan.sound_modules != expected.sound_modules
    {
        report.add("invalid overlay mapping", 0, "section placement mismatch");
    }
    if !expected.overlays.is_empty()
        && (plan.indirect != expected.indirect
            || plan.roots != expected.roots
            || plan.cs_at != expected.cs_at
            || plan.code.len() != expected.code.len())
    {
        report.add(
            "invalid overlay graph",
            0,
            "instructions, segments, roots or indirect destinations differ",
        );
    }
    if plan.irq != expected.irq {
        report.add(
            "invalid interrupt polling",
            0,
            "hardware vector installation mismatch",
        );
    }
    if plan.x87 != expected.x87 {
        report.add("invalid x87 presence", 0, "x87 use mismatch");
    }
    for (&at, decoded) in &expected.code {
        match plan.code.get(&at) {
            None => report.add("missing instruction", at, "reachable from discovery"),
            Some(i)
                if i.opcode != decoded.opcode
                    || i.prefixes != decoded.prefixes
                    || i.ops != decoded.ops
                    || i.control != decoded.control
                    || i.fallthrough != decoded.fallthrough
                    || i.bytes != decoded.bytes =>
            {
                report.add(
                    "invalid decode",
                    at,
                    "instruction or flow differs from discovery",
                );
            }
            _ => {}
        }
    }
    let entry = usize::from(image.cs) * 16 + usize::from(image.ip);
    if !plan.roots.contains(&entry) {
        report.add("missing entry root", entry, "add MZ CS:IP to roots");
    }
    for &root in &plan.roots {
        if !plan.code.contains_key(&root) {
            report.add("undecoded root", root, "missing block entry");
        }
    }
    for (&at, targets) in &plan.indirect {
        if !plan.code.contains_key(&at) {
            report.add("unknown indirect site", at, "no decoded instruction");
        }
        for &target in targets {
            if !plan.roots.contains(&target) {
                report.add("missing indirect root", at, format!("target {target:05X}"));
            }
        }
    }
    for (&at, i) in &plan.code {
        let next = at.saturating_add(i.bytes.len());
        if at != i.at || i.bytes.is_empty() || image.code.get(at..next) != Some(&i.bytes) {
            report.add(
                "invalid decode",
                at,
                "instruction does not match load image",
            );
            return report.finish();
        }
        check_edges(image, plan, &expected, i, next, &mut report);
        if plan.seams.contains_key(&at) {
            continue;
        }
        if writes_cs(i, &expected) {
            report.add("dynamic code", at, format!("{} {:?}", i.opcode, i.ops));
        }
        match reloc::patch(image, i) {
            Err(reason) => report.add("relocation", at, reason),
            Ok(patched) => {
                if lower::lower(&patched).is_none_or(|body| body.trim().is_empty()) {
                    report.add(
                        "unsupported instruction",
                        at,
                        format!("{} {:?} {:02X?}", i.opcode, i.ops, i.bytes),
                    );
                }
            }
        }
    }
    // A lowerable INT is still a missed service boundary if the seam pass
    // skipped it. Recompute from the graph to catch stale or spurious rewrites
    // without parsing C or duplicating the service recognition rules.
    for (&at, body) in &expected.seams {
        if plan.seams.get(&at) != Some(body) || body.trim().is_empty() {
            report.add("missing or stale seam", at, format!("expected {body}"));
        }
    }
    for &at in plan.seams.keys() {
        if !expected.seams.contains_key(&at) {
            report.add("invalid seam", at, "no recognized service boundary");
        }
    }
    report.finish()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn fixture(bytes: &[u8]) -> (Image, Plan) {
        let image = Image {
            code: bytes.to_vec(),
            cs: 0,
            ip: 0,
            relocs: Default::default(),
        };
        let mut plan = crate::discover::discover(&image).unwrap();
        seam::analyze(&image, &mut plan).unwrap();
        (image, plan)
    }

    #[test]
    fn checks_callee_and_return_address_separately() {
        let (image, mut plan) = fixture(&[0xe8, 1, 0, 0xc3, 0xc3]);
        verify(&image, &plan).unwrap();
        plan.roots.remove(&3);
        plan.code.remove(&4);
        let error = verify(&image, &plan).unwrap_err();
        assert!(error.contains("missing return root"));
        assert!(error.contains("open direct edge"));
        assert!(error.contains("00000: call -> 00004"));
    }

    #[test]
    fn conditional_needs_taken_and_untaken_edges() {
        let (image, mut plan) = fixture(&[0x75, 0xfe, 0xc3]);
        verify(&image, &plan).unwrap();
        plan.code.get_mut(&0).unwrap().targets.clear();
        plan.code.remove(&2);
        let error = verify(&image, &plan).unwrap_err();
        assert!(error.contains("invalid direct target"));
        assert!(error.contains("open fallthrough"));
    }

    #[test]
    fn aliased_jump_requires_both_wrapped_and_unwrapped_targets() {
        // Far call to 1:0000, then a short jump to 0:0010. The shared
        // instruction jumps back five bytes from IP after the instruction.
        let mut bytes = vec![0x9a, 0, 0, 1, 0, 0xeb, 9];
        bytes.resize(16, 0xc3);
        bytes.extend([0xeb, 0xfb]);
        bytes.resize(65552, 0xc3);
        let (image, mut plan) = fixture(&bytes);
        plan.code.get_mut(&16).unwrap().targets = vec![65549, 13];
        verify(&image, &plan).unwrap();
        for targets in [vec![13], vec![65549], vec![13, 13], vec![13, 65549, 5]] {
            plan.code.get_mut(&16).unwrap().targets = targets;
            assert!(verify(&image, &plan)
                .unwrap_err()
                .contains("invalid direct target"));
        }
        plan.code.get_mut(&16).unwrap().targets = vec![13, 65549];
        plan.code.remove(&65549);
        assert!(verify(&image, &plan)
            .unwrap_err()
            .contains("open direct edge"));
    }

    #[test]
    fn rejects_same_low_word_without_a_second_cs_alias() {
        let mut bytes = vec![0xeb, 11];
        bytes.resize(65550, 0xc3);
        let (image, mut plan) = fixture(&bytes);
        let mut extra = plan.code[&13].clone();
        extra.at = 65549;
        plan.code.insert(extra.at, extra);
        plan.code.get_mut(&0).unwrap().targets.push(65549);
        assert!(verify(&image, &plan)
            .unwrap_err()
            .contains("invalid direct target"));
    }

    #[test]
    fn exit_requires_the_analyzed_seam() {
        let (image, mut plan) = fixture(&[0xb4, 0x4c, 0xcd, 0x21]);
        verify(&image, &plan).unwrap();
        plan.seams.clear();
        assert!(verify(&image, &plan)
            .unwrap_err()
            .contains("missing or stale seam"));
        plan.seams.insert(2, "dos_interrupt(3);".into());
        assert!(verify(&image, &plan)
            .unwrap_err()
            .contains("missing or stale seam"));
    }

    #[test]
    fn indirect_requires_decoded_dispatch_roots() {
        let (image, mut plan) = fixture(&[0xff, 0xe0]); // jmp ax
        plan.indirect.clear();
        let error = verify(&image, &plan).unwrap_err();
        assert!(error.contains("unresolved indirect"));
        assert!(!error.contains("unsupported instruction"));
        plan.indirect.insert(0, [0].into());
        verify(&image, &plan).unwrap();
        plan.indirect.insert(0, [1].into());
        assert!(verify(&image, &plan)
            .unwrap_err()
            .contains("missing indirect root"));
        plan.roots.insert(1);
        assert!(verify(&image, &plan)
            .unwrap_err()
            .contains("undecoded root"));
    }

    #[test]
    fn rejects_cs_store_but_permits_table_read() {
        let (image, plan) = fixture(&[0x2e, 0xa1, 0, 0, 0xc3]);
        verify(&image, &plan).unwrap();
        let (image, plan) = fixture(&[0x2e, 0xa3, 0, 0, 0xc3]);
        assert!(verify(&image, &plan).unwrap_err().contains("dynamic code"));
    }

    #[test]
    fn cs_data_store_must_miss_every_instruction_byte() {
        let (image, plan) = fixture(&[0x2e, 0xa3, 5, 0, 0xc3, 0, 0]);
        verify(&image, &plan).unwrap();
        for bytes in [
            &[0x2e, 0xa3, 3, 0, 0xc3][..],               // end of MOV and RET
            &[0x2e, 0x89, 7, 0xc3],                      // indexed store
            &[0xeb, 2, 0, 0, 0x2e, 0xa3, 3, 0, 0xc3],    // starts in data, ends in code
            &[0xeb, 1, 0, 0x2e, 0xdd, 0x36, 2, 0, 0xc3], // FNSAVE
        ] {
            let (image, plan) = fixture(bytes);
            assert!(verify(&image, &plan).unwrap_err().contains("dynamic code"));
        }
    }

    #[test]
    fn unsupported_opcode_cannot_hide_behind_arbitrary_seam() {
        let (image, mut plan) = fixture(&[0x0f, 0x0b, 0xc3]); // ud2
        assert!(verify(&image, &plan)
            .unwrap_err()
            .contains("unsupported instruction"));
        plan.seams.insert(0, ";".into());
        assert!(verify(&image, &plan).unwrap_err().contains("invalid seam"));
    }

    #[test]
    fn rejects_stale_prefix_metadata() {
        let (image, mut plan) = fixture(&[0xf3, 0xa5, 0xc3]);
        plan.code.get_mut(&0).unwrap().prefixes.repeat = crate::Repeat::None;
        assert!(verify(&image, &plan)
            .unwrap_err()
            .contains("invalid decode"));
    }

    #[test]
    fn checks_original_bytes_and_relocations() {
        let (mut image, plan) = fixture(&[0xb8, 0, 0, 0xc3]);
        image.relocs.insert(1);
        verify(&image, &plan).unwrap();
        image.relocs.insert(2);
        assert!(verify(&image, &plan).unwrap_err().contains("relocation"));
        image.code[0] = 0x90;
        assert!(verify(&image, &plan)
            .unwrap_err()
            .contains("invalid decode"));
    }
}
