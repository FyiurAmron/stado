//! Conservative destinations for indirect calls in Borland large-model code
//! whose pointer passes through structs, parameters or copied tables.
//!
//! DOS can relocate a far code pointer only if its segment word has an MZ
//! relocation, so the far functions whose address is taken are enumerable:
//! relocated pointers in data, and immediates of decoded instructions. An
//! unresolved far call gets all of them, a near call those in its segment.
//! Dispatch accepts any root, so extra candidates cost only translation time.
//!
//! A relocated word can also name data or belong to undecoded code. Accept a
//! destination only if it has a compiler prologue, or is a C++ catch block,
//! and all of its local paths decode. Assembly modules that build pointers from
//! LEA constants and CS need no prologue. A pointer to any other routine is
//! not a candidate: calling it traps at run time.
use crate::discover::{direct, linear, Address, Decoder};
use crate::{Code, Image, Insn, Op, Opcode, Reg};
use std::collections::{BTreeMap, BTreeSet};

type Entries = BTreeSet<Address>;

fn word(d: &[u8], at: usize) -> Option<u16> {
    Some(u16::from_le_bytes(d.get(at..at + 2)?.try_into().ok()?))
}

fn prologue(d: &[u8], at: usize) -> bool {
    let body = d.get(at..).unwrap_or_default();
    matches!(
        body,
        // PUSH BP; MOV BP,SP or ENTER n,0 or PUSH SI; PUSH DI
        [0x55, 0x8b, 0xec, ..] | [0xc8, _, _, 0, ..] | [0x56, 0x57, ..]
    )
}

// Exception tables point at catch blocks in the middle of a function. The
// protected code before the block jumps over it.
fn catch_block(code: &Code, at: usize) -> bool {
    code.range(..at).next_back().is_some_and(|(&p, i)| {
        p + i.bytes.len() == at
            && i.opcode == Opcode::Jmp
            && matches!(i.targets.as_slice(), [end] if (at + 1..at + 256).contains(end))
    })
}

// Is this offset within a decoded instruction rather than at its start?
fn splits(code: &Code, at: usize) -> bool {
    !code.contains_key(&at)
        && code
            .range(at.saturating_sub(14)..at)
            .any(|(&p, i)| p + i.bytes.len() > at)
}

/// Follow local paths without adding them to the graph. Do not enter callees:
/// discovery reports an undecodable one if the candidate is accepted.
fn decodes(decoder: &Decoder, image: &Image, code: &Code, entry: Address) -> bool {
    let mut pending = vec![entry];
    let mut seen = BTreeSet::new();
    while let Some(addr) = pending.pop() {
        let at = linear(addr);
        if code.contains_key(&at) || !seen.insert(addr) {
            continue;
        }
        if splits(code, at) {
            return false;
        }
        let Some(i) = decoder.decode(&image.code, at) else {
            return false;
        };
        let next = (addr.0, addr.1.wrapping_add(i.bytes.len() as u16));
        if !i.opcode.is_call() && i.opcode != Opcode::Ljmp {
            pending.extend(direct(&i, next));
        }
        if i.fallthrough {
            pending.push(next);
        }
    }
    true
}

fn relocated(image: &Image, i: &Insn) -> bool {
    let end = i.at + i.bytes.len();
    image.relocs.range(i.at..end).next().is_some()
}

fn immediate(i: &Insn) -> Option<u16> {
    match (i.opcode, i.ops.as_slice()) {
        (Opcode::Push, [Op::Imm(v)]) | (Opcode::Mov, [_, Op::Imm(v)]) => Some(*v as u16),
        _ => None,
    }
}

// Are these the two halves of one far pointer, segment first? Argument lists
// push the segment before the offset. Stores can use either order.
pub(crate) fn paired(seg: &Insn, off: &Insn) -> bool {
    match (
        seg.opcode,
        seg.ops.as_slice(),
        off.opcode,
        off.ops.as_slice(),
    ) {
        (Opcode::Push, _, Opcode::Push, _) => seg.at < off.at,
        (Opcode::Mov, [Op::Reg(Reg::DX), _], Opcode::Mov, [Op::Reg(Reg::AX), _]) => true,
        (
            Opcode::Mov,
            [Op::Mem {
                seg: s,
                base: b,
                index: x,
                disp: high,
                width: 2,
            }, _],
            Opcode::Mov,
            [Op::Mem {
                seg: t,
                base: c,
                index: y,
                disp: low,
                width: 2,
            }, _],
        ) => (s, b, x) == (t, c, y) && *high as u16 == (*low as u16).wrapping_add(2),
        _ => false,
    }
}

fn after<'a>(code: &'a Code, i: &Insn) -> Option<&'a Insn> {
    code.get(&(i.at + i.bytes.len()))
}

fn previous<'a>(code: &'a Code, i: &Insn) -> Option<&'a Insn> {
    let (&at, p) = code.range(..i.at).next_back()?;
    (at + p.bytes.len() == i.at).then_some(p)
}

// Segments come from a relocated immediate, or from CS for a function in the
// same module. Look through MOV AX,segment; PUSH AX; MOV AX,offset; PUSH AX.
fn taken_by_code(image: &Image, code: &Code, visited: &Entries) -> Entries {
    let mut out = Entries::new();
    for &(cs, ip) in visited {
        let Some(i) = code.get(&linear((cs, ip))) else {
            continue;
        };
        let seg = match (i.opcode, i.ops.as_slice()) {
            (Opcode::Push, [Op::Reg(Reg::CS)]) | (Opcode::Mov, [_, Op::Reg(Reg::CS)]) => cs,
            _ if relocated(image, i) => match immediate(i) {
                Some(seg) => seg,
                None => continue,
            },
            _ => continue,
        };
        let next = after(code, i);
        for off in [next, previous(code, i)].into_iter().flatten() {
            if paired(i, off) && !relocated(image, off) {
                out.extend(immediate(off).map(|ip| (seg, ip)));
            }
        }
        let push_ax = |j: &&Insn| j.bytes == [0x50];
        if let [Op::Reg(Reg::AX), _] = i.ops.as_slice() {
            let off = next
                .filter(push_ax)
                .and_then(|j| after(code, j))
                .filter(|j| j.bytes[0] == 0xb8 && !relocated(image, j));
            if off
                .and_then(|j| after(code, j))
                .is_some_and(|j| push_ax(&j))
            {
                out.extend(off.and_then(immediate).map(|ip| (seg, ip)));
            }
        }
    }
    out
}

// Assembly modules load a routine with LEA reg,[routine], hand it over in a
// register and store it next to CS: MOV [m],reg; MOV [m+2],CS. If a module
// has such a store, any of its LEA constants can be the routine. They have no
// compiler prologue; offsets of data reach beyond the code segments.
fn taken_by_lea(image: &Image, code: &Code, visited: &Entries, dgroup: usize) -> Entries {
    let absolute = |op: &Op| match op {
        Op::Mem {
            base: Reg::Absent,
            index: Reg::Absent,
            disp,
            ..
        } => Some(*disp as u16),
        _ => None,
    };
    let at = |&(cs, ip): &Address| code.get(&linear((cs, ip))).map(|i| (cs, i));
    let modules: BTreeSet<u16> = visited
        .iter()
        .filter_map(at)
        .filter(|(_, i)| matches!((i.opcode, &i.ops[..]), (Opcode::Mov, [_, Op::Reg(Reg::CS)])))
        .filter(|(_, i)| {
            previous(code, i).is_some_and(|j| {
                paired(i, j) && matches!(j.ops.as_slice(), [_, Op::Reg(r)] if *r != Reg::CS)
            })
        })
        .map(|(cs, _)| cs)
        .collect();
    visited
        .iter()
        .filter(|(cs, _)| modules.contains(cs))
        .filter_map(at)
        .filter(|(_, i)| i.opcode == Opcode::Lea && !relocated(image, i))
        .filter_map(|(cs, i)| Some((cs, absolute(i.ops.get(1)?)?)))
        .filter(|&addr| linear(addr) < dgroup)
        .collect()
}

// Include tables that the compiler places between functions, such as the
// destructor lists for C++ exceptions, but not operands of decoded code.
fn taken_by_data(image: &Image, code: &Code, dgroup: usize) -> Entries {
    let d = &image.code;
    let operand = |at: usize| code.contains_key(&at) || splits(code, at);
    image
        .relocs
        .iter()
        .filter(|&&r| r >= 2 && !(r - 2..r + 2).any(operand))
        .filter_map(|&r| Some((word(d, r)?, word(d, r - 2)?)))
        .filter(|&(seg, _)| usize::from(seg) * 16 < dgroup)
        .collect()
}

fn frame_slot(op: &Op) -> Option<u16> {
    match op {
        Op::Mem {
            seg: Reg::SS,
            base: Reg::BP,
            index: Reg::Absent,
            disp,
            ..
        } => Some(*disp as u16),
        _ => None,
    }
}

// Constants stored in a local variable by code that shares its frame,
// including helpers called without a prologue of their own.
fn local_constants(
    image: &Image,
    code: &Code,
    indirect: &BTreeMap<usize, BTreeSet<usize>>,
    site: usize,
    slot: u16,
) -> BTreeSet<u16> {
    let mut out = BTreeSet::new();
    let Some((&entry, _)) = code
        .range(..site)
        .rev()
        .find(|(&at, _)| prologue(&image.code, at) && image.code[at] != 0x56)
    else {
        return out;
    };
    let mut pending = vec![entry];
    let mut seen = BTreeSet::new();
    while let Some(at) = pending.pop() {
        if (at != entry && prologue(&image.code, at) && image.code[at] != 0x56) || !seen.insert(at)
        {
            continue;
        }
        let Some(i) = code.get(&at) else { continue };
        if i.fallthrough {
            pending.push(at + i.bytes.len());
        }
        if i.opcode != Opcode::Lcall {
            pending.extend(&i.targets);
            if i.opcode.is_jump() {
                pending.extend(indirect.get(&at).into_iter().flatten());
            }
        }
        if let (Opcode::Mov, [dst, src]) = (i.opcode, i.ops.as_slice()) {
            if frame_slot(dst) != Some(slot) || relocated(image, i) {
                continue;
            }
            match src {
                Op::Imm(v) => {
                    out.insert(*v as u16);
                }
                Op::Reg(r) => {
                    let load = previous(code, i).filter(|j| !relocated(image, j));
                    if let Some([Op::Reg(s), Op::Imm(v)]) = load
                        .filter(|j| j.opcode == Opcode::Mov)
                        .map(|j| j.ops.as_slice())
                    {
                        if r == s {
                            out.insert(*v as u16);
                        }
                    }
                }
                _ => {}
            }
        }
    }
    out.remove(&0);
    out
}

// int86x and similar thunks assemble instructions in a local buffer. Its
// segment is SS, so no function in the image is a possible destination.
fn calls_stack(code: &Code, i: &Insn) -> bool {
    let Some(slot) = i.ops.first().and_then(frame_slot) else {
        return false;
    };
    code.range(i.at.saturating_sub(128)..i.at).any(|(_, j)| {
        matches!((j.opcode, j.ops.as_slice()), (Opcode::Mov, [dst, Op::Reg(Reg::SS)])
            if frame_slot(dst) == Some(slot.wrapping_add(2)))
    })
}

// An interrupt handler that chains to the vector it replaced, with the flags
// pushed just before the call or saved for a call at the handler's end. The
// original owner is normally DOS or the BIOS, so do not guess a function here.
fn chains_vector(code: &Code, i: &Insn) -> bool {
    if previous(code, i).is_some_and(|j| j.opcode == Opcode::Pushf) {
        return true;
    }
    let mut next = after(code, i);
    while let Some(j) = next.filter(|j| matches!(j.opcode, Opcode::Pop | Opcode::Popaw)) {
        next = after(code, j);
    }
    next.is_some_and(|j| j.opcode == Opcode::Iret)
}

/// Candidates for calls that the precise rules left without a destination.
/// Keep segments: a near branch in a callee can wrap differently under others.
pub(crate) fn candidates(
    decoder: &Decoder,
    image: &Image,
    code: &Code,
    visited: &Entries,
    indirect: &BTreeMap<usize, BTreeSet<usize>>,
) -> BTreeMap<usize, Entries> {
    let mut result = BTreeMap::new();
    let Some(dgroup) = crate::indirect::borland_dgroup(image) else {
        return result;
    };
    let overlays = crate::indirect::overlays(image, code, indirect);
    let sites: Vec<_> = code
        .values()
        .filter(|i| i.opcode.is_call() && matches!(i.ops.as_slice(), [Op::Mem { .. }]))
        .filter(|i| indirect.get(&i.at).is_none_or(BTreeSet::is_empty))
        .filter(|i| !overlays.contains(&i.at))
        .filter(|i| !calls_stack(code, i) && !chains_vector(code, i))
        .filter(|i| !crate::indirect::empty_crt_call(image, code, i.at))
        .collect();
    if sites.is_empty() {
        return result;
    }
    let accept = |&addr: &Address| {
        prologue(&image.code, linear(addr)) && decodes(decoder, image, code, addr)
    };
    let mut far = taken_by_code(image, code, visited);
    far.retain(accept);
    far.extend(
        taken_by_data(image, code, dgroup)
            .into_iter()
            .filter(|&addr| prologue(&image.code, linear(addr)) || catch_block(code, linear(addr)))
            .filter(|&addr| decodes(decoder, image, code, addr)),
    );
    far.extend(
        taken_by_lea(image, code, visited, dgroup)
            .into_iter()
            .filter(|&addr| decodes(decoder, image, code, addr)),
    );
    let mut near = BTreeMap::<u16, Entries>::new();
    for i in sites {
        if i.opcode == Opcode::Lcall {
            result.insert(i.at, far.clone());
            continue;
        }
        let Some(slot) = frame_slot(&i.ops[0]) else {
            continue;
        };
        let local = local_constants(image, code, indirect, i.at, slot);
        let mut set = Entries::new();
        for cs in segments(visited, i.at) {
            if local.is_empty() {
                set.extend(
                    near.entry(cs)
                        .or_insert_with(|| {
                            let mut set: Entries = visited
                                .range((cs, 0)..=(cs, u16::MAX))
                                .filter_map(|&addr| code.get(&linear(addr)))
                                .filter(|j| !relocated(image, j))
                                .filter_map(|j| Some((cs, immediate(j)?)))
                                .filter(accept)
                                .collect();
                            set.extend(far.range((cs, 0)..=(cs, u16::MAX)));
                            set
                        })
                        .iter(),
                );
            } else {
                set.extend(
                    local
                        .iter()
                        .map(|&ip| (cs, ip))
                        .filter(|&addr| decodes(decoder, image, code, addr)),
                );
            }
        }
        result.insert(i.at, set);
    }
    result
}

fn segments(visited: &Entries, at: usize) -> BTreeSet<u16> {
    (at.saturating_sub(65535).div_ceil(16)..=at / 16)
        .filter_map(|seg| {
            let addr = (u16::try_from(seg).ok()?, (at - seg * 16) as u16);
            visited.contains(&addr).then_some(addr.0)
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    const DS: usize = 0x400;

    // Borland startup code, the tested code at 12, then blocks at fixed offsets.
    fn image(body: &[u8], blocks: &[(usize, &[u8])], relocs: &[usize]) -> Image {
        let mut code = vec![0xcb; 0x480];
        code[..12].copy_from_slice(&[
            0xba, 0x40, 0, 0x2e, 0x89, 0x16, 0xf0, 3, 0xb4, 0x30, 0xcd, 0x21,
        ]);
        code[DS..].fill(0);
        for &(at, bytes) in [(12, body)].iter().chain(blocks) {
            code[at..at + bytes.len()].copy_from_slice(bytes);
        }
        Image {
            code,
            cs: 0,
            ip: 0,
            relocs: relocs.iter().copied().chain([1]).collect(),
        }
    }

    fn check(image: &Image) -> Result<crate::Plan, String> {
        let mut plan = crate::discover::discover(image)?;
        crate::seam::analyze(image, &mut plan)?;
        crate::verify::verify(image, &plan).map(|_| plan)
    }

    const FUNCTION: &[u8] = &[0x55, 0x8b, 0xec, 0x5d, 0xcb];

    #[test]
    fn far_call_reaches_only_functions_named_by_data() {
        let mut img = image(
            &[0xff, 0x1e, 0x10, 0, 0xcb], // call far [10]; retf
            &[
                (0x100, FUNCTION),
                (0x110, &[14, 0, 3, 0]),                        // no prologue
                (0x120, &[0x55, 0x8b, 0xec, 0xff, 0xff, 0xff]), // undecodable
                (0x130, FUNCTION),                              // no relocation
                (
                    DS + 0x20,
                    &[0, 1, 0, 0, 0x10, 1, 0, 0, 0x20, 1, 0, 0, 0x30, 1, 0, 0],
                ),
            ],
            &[DS + 0x22, DS + 0x26, DS + 0x2a],
        );
        assert_eq!(check(&img).unwrap().indirect[&12], [0x100].into());

        // The rule relies on the Borland memory model.
        img.relocs.remove(&1);
        assert!(check(&img).unwrap_err().contains("unresolved indirect (1)"));
    }

    #[test]
    fn far_pointers_are_assembled_from_immediates() {
        let body = [
            0x68, 0, 0, 0x68, 0, 1, // push seg; push 100
            0x26, 0xc7, 0x47, 6, 0, 0, 0x26, 0xc7, 0x47, 4, 0x10, 1, // es:[bx+4] = seg:110
            0xba, 0, 0, 0xb8, 0x20, 1, // mov dx,seg; mov ax,120
            0xb8, 0, 0, 0x50, 0xb8, 0x30, 1, 0x50, // push seg; push 130 through AX
            0x0e, 0x68, 0x40, 1, // push cs; push 140
            0x26, 0xc7, 0x47, 6, 0, 0, 0x26, 0xc7, 0x47, 8, 0x50, 1, // unrelated fields
            0xff, 0x1e, 0x10, 0, 0xcb, // call far [10]; retf
            0x68, 0, 0, 0x68, 0x60, 1, // unreachable
        ];
        let functions: Vec<_> = (0x100..0x170)
            .step_by(16)
            .map(|at| (at, FUNCTION))
            .collect();
        let img = image(&body, &functions, &[13, 22, 31, 37, 52, 66]);
        assert_eq!(
            check(&img).unwrap().indirect[&(12 + 48)],
            [0x100, 0x110, 0x120, 0x130, 0x140].into()
        );
    }

    #[test]
    fn assembly_module_loads_routines_with_lea() {
        let mut body = [
            0x8d, 0x06, 0, 1, // lea ax,[100h]
            0x8d, 0x3e, 0x10, 0, // lea di,[10h]
            0x8d, 0x1e, 0, 0x90, // lea bx,[9000h] (data)
            0x89, 0x05, 0x8c, 0x4d, 2, // mov [di],ax; mov [di+2],cs
            0xff, 0x1e, 0x10, 0, 0xcb, // call far [10]; retf
        ];
        let routine: (usize, &[u8]) = (0x100, &[0xb0, 1, 0xcb]);
        let plan = check(&image(&body, &[routine], &[])).unwrap();
        assert!(plan.indirect[&29].contains(&0x100));
        assert!(!plan.roots.contains(&0x9000));
        // Without a CS store, the offset names no function.
        body[15] = 0x5d; // mov [di+2],bx
        body[14] = 0x89;
        assert!(check(&image(&body, &[routine], &[])).is_err());
    }

    #[test]
    fn module_entered_by_pointer_keeps_its_segment() {
        let img = image(
            &[0xff, 0x1e, 0x10, 0, 0xcb],
            &[
                // 10:0 has a switch table relative to its own CS.
                (
                    0x100,
                    &[
                        0x55, 0x8b, 0xec, 0x83, 0xfb, 1, 0x77, 7, 3, 0xdb, 0x2e, 0xff, 0xa7, 17, 0,
                        0x5d, 0xcb, 15, 0, 16, 0,
                    ],
                ),
                (DS + 0x20, &[0, 0, 0x10, 0]),
            ],
            &[DS + 0x22],
        );
        let plan = check(&img).unwrap();
        assert_eq!(plan.indirect[&0x10a], [0x10f, 0x110].into());
    }

    #[test]
    fn near_call_uses_local_constants_or_functions_in_its_segment() {
        let body = [
            0x55, 0x8b, 0xec, 0xe8, 16, 0, // push bp; mov bp,sp; call helper
            0xff, 0x56, 0xf0, 0xff, 0x56, 4, 0xb8, 0, 1, 0xb8, 0x18, 1, 0x5d, 0xcb, 0x90,
            // helper: mov ax,110; mov [bp-10],ax; ret
            0x90, 0xb8, 0x10, 1, 0x89, 0x46, 0xf0, 0xc3,
        ];
        let img = image(
            &body,
            &[(0x100, &[0x55, 0x8b, 0xec, 0x5d, 0xc3]), (0x110, &[0xc3])],
            &[],
        );
        let plan = check(&img).unwrap();
        assert_eq!(plan.indirect[&18], [0x110].into());
        assert_eq!(plan.indirect[&21], [0x100].into());
    }

    #[test]
    fn generated_code_and_misaligned_chains_stay_unresolved() {
        let blocks: &[(usize, &[u8])] = &[(0x100, FUNCTION), (DS + 0x20, &[0, 1, 0, 0])];
        for body in [
            // mov [bp-2],ss; call far [bp-4]
            &[
                0x55, 0x8b, 0xec, 0x8c, 0x56, 0xfe, 0xff, 0x5e, 0xfc, 0x5d, 0xcb,
            ][..],
            // Not a chain: PUSHF must directly precede the call.
            &[0x9c, 0x50, 0xff, 0x1e, 0x10, 0, 0x58, 0xcf], // ...; pop ax; iret
        ] {
            let error = check(&image(body, blocks, &[DS + 0x22])).unwrap_err();
            assert!(error.contains("unresolved indirect (1)"), "{error}");
        }
    }

    #[test]
    fn exception_table_names_a_catch_block() {
        let img = image(
            &[
                0xff, 0x1e, 0x10, 0, 0xeb, 2, // call far [10]; jmp over the block
                0x90, 0x90, 0xcb, // catch block; retf
            ],
            &[(0x200, &[0, 0, 18, 0, 0, 0, 20, 0, 0, 0])],
            &[0x204, 0x208],
        );
        assert_eq!(check(&img).unwrap().indirect[&12], [18].into());
    }
}
