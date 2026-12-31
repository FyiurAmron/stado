//! Interrupt handlers installed via DOS or through a C library. Their far
//! addresses can be data or call arguments rather than direct transfers.

use crate::discover::{linear, Address, Decoder};
use crate::{Image, Insn, Opcode};

/// Vectors raised by the PIC, or by the BIOS timer handler.
pub fn irq(n: u8) -> bool {
    matches!(n, 8..=15 | 0x1c | 0x70..=0x77)
}

// INT 33h: set or exchange the event handler. Both forms put the handler's
// own CS in ES and take DX from a constant offset. A zero mask removes it.
pub(crate) fn mouse(decoder: &Decoder, image: &Image, cs: u16, at: usize) -> Option<Address> {
    use crate::Op::{Imm, Mem, Reg as R};
    use crate::Reg::*;
    use Opcode::*;
    let before = image.code.get(linear((cs, 0))..at)?;
    [14, 11].into_iter().find_map(|len| {
        let start = before.len().checked_sub(len)?;
        let [a, b, c, d, e] = decoder.sequence(before, start)?;
        if e.at + e.bytes.len() != before.len() {
            return None;
        }
        let (service, events, src, dest, offset) = if a.is(Push, &[R(CS)]) {
            (e, c, a, b, d)
        } else if a.opcode == Mov && matches!(a.ops.first(), Some(R(CX))) {
            (e, a, b, c, d)
        } else {
            (a, b, c, d, e)
        };
        if service.opcode != Mov
            || !matches!(service.ops[..], [R(AX), Imm(0x0c | 0x14)])
            || events.opcode != Mov
            || !matches!(events.ops[..], [R(CX), Imm(mask)] if mask as u8 != 0)
            || image
                .relocs
                .range((at - len).saturating_sub(1)..at + 2)
                .next()
                .is_some()
        {
            return None;
        }
        let ip = match (offset.opcode, offset.ops.as_slice()) {
            (
                Lea,
                [R(DX), Mem {
                    base: Absent,
                    index: Absent,
                    disp,
                    ..
                }],
            ) if src.is(Mov, &[R(DX), R(CS)]) && dest.is(Mov, &[R(ES), R(DX)]) => *disp,
            (Mov, [R(DX), Imm(ip)]) if src.is(Push, &[R(CS)]) && dest.is(Pop, &[R(ES)]) => *ip,
            _ => return None,
        };
        Some((cs, ip as u16))
    })
}

// MOV AH,25h; MOV AL,n; LDS DX,CS:[pointer]; INT 21h.
pub(crate) fn installed(image: &Image, cs: u16, at: usize) -> Option<(u8, Address)> {
    let &[.., 0xb4, 0x25, 0xb0, n, 0x2e, 0xc5, 0x16, a, b] = image.code.get(..at)? else {
        return None;
    };
    let p = linear((cs, u16::from_le_bytes([a, b])));
    let &[l, h, c, d] = image.code.get(p..p + 4)? else {
        return None;
    };
    image
        .relocs
        .range(p.saturating_sub(1)..p + 4)
        .copied()
        .eq([p + 2])
        .then_some((n, (u16::from_le_bytes([c, d]), u16::from_le_bytes([l, h]))))
}

// DOS 35h leaves the previous vector in ES:BX. A handler can chain by
// installing that pair into an EA instruction. Identify the placeholder
// before following it: 0000:0000 is not a real direct destination.
pub(crate) fn chain(image: &Image, cs: u16, ip: u16) -> Option<usize> {
    let slot = ip.checked_add(1)?;
    let high = slot.checked_add(2)?;
    let base = linear((cs, 0));
    let end = (base + 65536).min(image.code.len());
    let patch = base + usize::from(ip);
    if patch + 5 > end
        || image
            .relocs
            .range(patch.saturating_sub(1)..patch + 5)
            .next()
            .is_some()
    {
        return None;
    }
    image.code[base..end].windows(27).enumerate().find_map(|(offset, s)| {
        let &[0xb4, 0x35, 0xb0, n, 0xcd, 0x21, 0x2e, 0x89, 0x1e, a, b,
            0x2e, 0x8c, 6, c, d, .., 0xcd, 0x21] = s else { return None };
        let at = base + offset;
        (irq(n) && u16::from_le_bytes([a, b]) == slot && u16::from_le_bytes([c, d]) == high
            && installed(image, cs, at + 25)?.0 == n
            && image.relocs.range(at.saturating_sub(1)..at+27).next().is_none())
            .then_some(at)
    })
}

// Borland setvect(int, void interrupt (*)()): PUSH BP; MOV BP,SP; save
// SI/DI; MOV AH,25h; MOV AL,[bp+n]; PUSH DS; LDS DX,[bp+n+2]; INT 21h.
// Instead of SI/DI, version 2 can save DS and load the module's own.
fn setvect(d: &[u8], entry: usize) -> bool {
    let Some([0x55, 0x8b, 0xec, body @ ..]) = d.get(entry..) else {
        return false;
    };
    let body = match body {
        [0x56, 0x57, body @ ..] => body,
        [0x1e, 0xb8, _, _, 0x8e, 0xd8, body @ ..] => body,
        _ => body,
    };
    matches!(body, [0xb4, 0x25, 0x8a, 0x46, n @ (4 | 6), 0x1e, 0xc5, 0x56, p, 0xcd, 0x21, 0x1f, ..]
        if *p == n + 2)
}

// The call and any MOV AX,vector before it can be the tail shared by
// several branches, each of which has already pushed its handler address.
// `pushed` tells whether the bytes before `end` include PUSH AX.
fn setvect_args(image: &Image, cs: u16, end: usize, pushed: bool) -> Option<(u8, Address)> {
    let d = &image.code;
    let word = |at: usize| u16::from_le_bytes([d[at], d[at + 1]]);
    let (vector, end) = match (&d[..end], pushed) {
        ([.., 0xb8, n, 0, 0x50], true) => (*n, end - 4),
        ([.., 0xb8, n, 0], false) => (*n, end - 3),
        ([.., 0x33, 0xc0, 0x50], true) => (0, end - 3),
        ([.., 0x68, n, 0], true) => (*n, end - 3),
        ([.., 0x6a, n], true) => (*n, end - 2),
        _ => return None,
    };
    // PUSH CS; MOV AX,offset; PUSH AX names a handler in the same segment.
    if let [.., 0x0e, 0xb8, l, h, 0x50] = &d[..end] {
        let handler = (cs, u16::from_le_bytes([*l, *h]));
        return (linear(handler) < d.len()).then_some((vector, handler));
    }
    // Otherwise the segment must be a relocated immediate.
    let (seg, off) = match &d[..end] {
        [.., 0xb8, _, _, 0x50, 0xb8, _, _, 0x50] => (end - 7, end - 3),
        [.., 0x68, _, _, 0x68, _, _] => (end - 5, end - 2),
        _ => return None,
    };
    let handler = (word(seg), word(off));
    (image.relocs.contains(&seg) && linear(handler) < d.len()).then_some((vector, handler))
}

fn dos_setvect(decoder: &Decoder, d: &[u8], entry: usize) -> bool {
    use crate::image::mem;
    use crate::Op::{Imm, Reg as R};
    use crate::Reg::*;
    use Opcode::*;

    if d.get(entry) != Some(&0x55) {
        return false;
    }
    let Some([save, frame, vector, ds, handler, service, dos]) = decoder.sequence(d, entry) else {
        return false;
    };
    save.is(Push, &[R(BP)])
        && frame.is(Mov, &[R(BP), R(SP)])
        && vector.is(Mov, &[R(AX), mem(BP, 6, 2)])
        && ds.is(Push, &[R(DS)])
        && handler.is(Lds, &[R(DX), mem(BP, 8, 4)])
        && service.is(Mov, &[R(AH), Imm(0x25)])
        && dos.is(Int, &[Imm(0x21)])
}

// Return the vector and handler that a CALL, or a JMP to a shared call
// tail, installs through setvect().
pub(crate) fn installs(
    decoder: &Decoder,
    image: &Image,
    i: &Insn,
    cs: u16,
    target: Address,
) -> Option<(u8, Address)> {
    let d = &image.code;
    let far = |at: usize| {
        let &[0x9a, a, b, c, e] = d.get(at..at + 5)? else {
            return None;
        };
        let addr = (u16::from_le_bytes([c, e]), u16::from_le_bytes([a, b]));
        image.relocs.contains(&(at + 3)).then_some(linear(addr))
    };
    match i.opcode {
        // Microsoft _dos_setvect(vector, handler). A restore can pass a
        // pointer read from data instead of a relocated code address.
        Opcode::Lcall if dos_setvect(decoder, d, linear(target)) => {
            let [.., 0xb8, a, b, 0xba, c, e, 0x52, 0x50, 0xb8, n, 0, 0x50] = &d[..i.at] else {
                return None;
            };
            image
                .relocs
                .range(i.at - 12..i.at)
                .copied()
                .eq([i.at - 8])
                .then_some((
                    *n,
                    (u16::from_le_bytes([*c, *e]), u16::from_le_bytes([*a, *b])),
                ))
        }
        Opcode::Lcall if setvect(d, linear(target)) => setvect_args(image, cs, i.at, true),
        Opcode::Call if setvect(d, linear(target)) => {
            let end = i.at - usize::from(d[..i.at].ends_with(&[0x0e]));
            let end = end - usize::from(d[..end].ends_with(&[0x90]));
            setvect_args(image, cs, end, true)
        }
        Opcode::Jmp => {
            let tail = linear(target);
            let callee = match d.get(tail..)? {
                [0x50, 0x9a, ..] => far(tail + 1)?,
                [0x50, 0x0e, 0xe8, a, b, ..] | [0x50, 0x90, 0x0e, 0xe8, a, b, ..] => {
                    let len = if d[tail + 1] == 0x0e { 5 } else { 6 };
                    let ip = target.1.wrapping_add(len);
                    let ip = ip.wrapping_add(u16::from_le_bytes([*a, *b]));
                    linear((target.0, ip))
                }
                _ => return None,
            };
            if !setvect(d, callee) {
                return None;
            }
            setvect_args(image, cs, i.at, false)
        }
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::discover::discover;

    fn image(bytes: &[u8]) -> Image {
        Image {
            code: bytes.to_vec(),
            cs: 0,
            ip: 0,
            relocs: Default::default(),
        }
    }

    #[test]
    fn mouse_service_can_follow_the_callback_arguments() {
        let decoder = Decoder::new(false).unwrap();
        for args in [[0x0e, 7, 0xb9, 31, 0], [0xb9, 1, 0, 0x0e, 7]] {
            let mut img = image(&args);
            img.code
                .extend([0xba, 14, 0, 0xb8, 12, 0, 0xcd, 0x33, 0xc3, 0xcb]);
            assert_eq!(mouse(&decoder, &img, 0, 11), Some((0, 14)));
            img.relocs.insert(6);
            assert_eq!(mouse(&decoder, &img, 0, 11), None);
        }
    }

    #[test]
    fn mouse_callback_is_a_far_root_only_for_an_installation() {
        let mut img = image(&[0; 0x21]);
        img.cs = 1;
        img.code[16..30].copy_from_slice(&[
            0xb8, 0x14, 0, 0xb9, 1, 0, 0x0e, 0x07, 0xba, 16, 0, 0xcd, 0x33, 0xc3,
        ]);
        img.code[32] = 0xcb;
        let mut plan = discover(&img).unwrap();
        assert!(plan.irq && plan.roots.contains(&32));
        assert_eq!(plan.mouse, [(1, 16)].into());
        crate::seam::analyze(&img, &mut plan).unwrap();
        crate::verify::verify(&img, &plan).unwrap();
        plan.mouse.clear();
        assert!(crate::verify::verify(&img, &plan).is_err());
        plan.mouse.insert((1, 16));
        plan.roots.remove(&32);
        assert!(crate::verify::verify(&img, &plan).is_err());
        assert!(crate::discover::driver(&img, [(1, 0)].into()).is_err());
        assert!(crate::discover::overlay(&img, 0x100, &[16].into()).is_err());
        img.relocs.insert(25);
        assert_eq!(mouse(&Decoder::new(false).unwrap(), &img, 1, 27), None);
        img.relocs.clear();
        img.code[20] = 0;
        let plan = discover(&img).unwrap();
        assert!(plan.mouse.is_empty() && !plan.irq && !plan.code.contains_key(&32));
        img.code[20] = 1;
        img.code[25] = 17;
        assert!(discover(&img).unwrap_err().contains("outside load module"));
    }

    #[test]
    fn saved_vector_patches_an_operand_without_decoding_zero() {
        let mut img = image(&[0; 0x44]);
        img.ip = 0x10;
        img.code[0x10..0x2c].copy_from_slice(&[
            0xb4, 0x35, 0xb0, 13, 0xcd, 0x21, // INT 21h, 350Dh
            0x2e, 0x89, 0x1e, 0x31, 0, 0x2e, 0x8c, 6, 0x33, 0, // save ES:BX
            0xb4, 0x25, 0xb0, 13, 0x2e, 0xc5, 0x16, 0x40, 0, 0xcd, 0x21, 0xc3,
        ]);
        img.code[0x30] = 0xea;
        img.code[0x40] = 0x30;
        img.relocs.insert(0x42);
        let mut plan = discover(&img).unwrap();
        assert!(plan.irq && plan.roots.contains(&0x30));
        assert!(!plan.code.contains_key(&0));
        assert!(plan.code[&0x30].targets.is_empty());
        assert!(plan.seams[&0x30].contains("GetMemAbsW"));
        crate::seam::analyze(&img, &mut plan).unwrap();
        crate::verify::verify(&img, &plan).unwrap();
        img.code[0x13] = 9;
        assert_eq!(chain(&img, 0, 0x30), None);
        img.code[0x13] = 13;
        img.relocs.clear();
        assert_eq!(chain(&img, 0, 0x30), None);
    }

    // PUSH BP; MOV BP,SP; PUSH SI; PUSH DI; MOV AH,25h; MOV AL,[bp+6];
    // PUSH DS; LDS DX,[bp+8]; INT 21h; POP DS; POP DI; POP SI; POP BP; RETF
    const SETVECT: [u8; 21] = [
        0x55, 0x8b, 0xec, 0x56, 0x57, 0xb4, 0x25, 0x8a, 0x46, 6, 0x1e, 0xc5, 0x56, 8, 0xcd, 0x21,
        0x1f, 0x5f, 0x5e, 0x5d, 0xcb,
    ];

    #[test]
    fn far_setvect_installs_a_relocated_handler() {
        // PUSH seg; PUSH 1; PUSH vector; CALL FAR 1:0010; RET; handler at 4:1.
        let mut code = vec![0x68, 4, 0, 0x68, 1, 0, 0x6a, 8, 0x9a, 0x10, 0, 1, 0, 0xc3];
        code.resize(32, 0x90);
        code.extend(SETVECT);
        code.resize(64, 0x90);
        code.extend([0xff, 0xcf]);
        let mut img = image(&code);
        img.relocs.extend([1, 11]);
        let p = discover(&img).unwrap();
        assert!(p.irq && p.roots.contains(&65));
        assert_eq!(p.code[&65].opcode, Opcode::Iret);
        img.code[7] = 0x23;
        let p = discover(&img).unwrap();
        assert!(!p.irq && p.roots.contains(&65));
        // Without a relocation the pushed segment is not a load address.
        img.relocs.remove(&1);
        assert!(!discover(&img).unwrap().roots.contains(&65));
    }

    #[test]
    fn setvect_with_its_own_data_segment_takes_a_handler_from_cs() {
        // PUSH CS; MOV AX,20h; PUSH AX; MOV AX,8; PUSH AX; CALL FAR 3:0; RET
        let mut code = vec![0x0e, 0xb8, 0x20, 0, 0x50, 0xb8, 8, 0, 0x50];
        code.extend([0x9a, 0, 0, 3, 0, 0xc3]);
        code.resize(0x20, 0x90);
        code.push(0xcf);
        code.resize(0x30, 0x90);
        // PUSH BP; MOV BP,SP; PUSH DS; MOV AX,DGROUP; MOV DS,AX; MOV AH,25h;
        // MOV AL,[bp+6]; PUSH DS; LDS DX,[bp+8]; INT 21h; POP DS; POP DS; ...
        code.extend([0x55, 0x8b, 0xec, 0x1e, 0xb8, 0, 0, 0x8e, 0xd8, 0xb4, 0x25]);
        code.extend([
            0x8a, 0x46, 6, 0x1e, 0xc5, 0x56, 8, 0xcd, 0x21, 0x1f, 0x1f, 0x5d, 0xcb,
        ]);
        let mut img = image(&code);
        img.relocs.insert(12);
        let p = discover(&img).unwrap();
        assert!(p.irq && p.roots.contains(&0x20));
    }

    #[test]
    fn shared_setvect_tail_keeps_each_branch_argument() {
        // JE second; push 0:30h, vector 0; JMP tail; second: push 0:31h,
        // vector 9; tail: PUSH AX; NOP; PUSH CS; CALL setvect; RET
        let mut code = vec![0x74, 13];
        for (handler, vector) in [(0x30, 0), (0x31, 9)] {
            code.extend([0xb8, 0, 0, 0x50, 0xb8, handler, 0, 0x50, 0xb8, vector, 0]);
            if vector == 0 {
                code.extend([0xeb, 11]);
            }
        }
        assert_eq!(code.len(), 26);
        code.extend([0x50, 0x90, 0x0e, 0xe8, 0x22, 0, 0xc3]);
        code.resize(0x30, 0x90);
        code.extend([0xcf, 0xcf]);
        code.resize(0x42, 0x90);
        code.extend(SETVECT);
        let mut img = image(&code);
        img.relocs.extend([3, 16]);
        let p = discover(&img).unwrap();
        assert!(p.irq);
        assert!(p.roots.contains(&0x30) && p.roots.contains(&0x31));
    }

    #[test]
    fn borland_startup_sets_divide_vector_before_loading_its_address() {
        // MOV AX,2500h; MOV DX,CS; MOV DS,DX; MOV DX,0Dh; INT 21h; RET; IRET
        let img = image(&[
            0xb8, 0, 0x25, 0x8c, 0xca, 0x8e, 0xda, 0xba, 13, 0, 0xcd, 0x21, 0xc3, 0xcf,
        ]);
        let p = discover(&img).unwrap();
        assert!(p.roots.contains(&13) && !p.irq);
    }
}
