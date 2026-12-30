//! Microsoft EXEPACK's 16-byte header. Decode the load module at build time;
//! the packed entry copies itself out of the image and is never a code root.
use crate::{mz::Executable, reloc, Image};
use std::collections::BTreeSet;

const MESSAGE: &[u8] = b"Packed file is corrupt";

pub(crate) fn expand(exe: &mut Executable) -> Result<(), String> {
    let image = &exe.image;
    let header = usize::from(image.ip);
    if !matches!(header, 16 | 18) {
        return Ok(());
    }
    // MZ entry validation guarantees that CS:0 through CS:IP are present.
    let (packed, stub) = image.code.split_at(usize::from(image.cs) * 16);
    if &stub[header - 2..header] != b"RB" {
        return Ok(());
    }
    let word = |at: usize| u16::from_le_bytes([stub[at], stub[at + 1]]);
    let body = &stub[header..];
    let message = body.windows(MESSAGE.len()).position(|w| w == MESSAGE);
    // An ordinary entry at 0010 or 0012 can have the letters RB before it.
    // Require either the unpacker's message or a plausible length field
    // covering the header, error text and 16 relocation block counts.
    if message.is_none() && (usize::from(word(6)) != stub.len() || body.len() < MESSAGE.len() + 32)
    {
        return Ok(());
    }
    if header != 16 {
        return Err("unsupported EXEPACK 18-byte header".into());
    }
    if !image.relocs.is_empty() {
        return Err("unexpected MZ relocations in EXEPACK input".into());
    }
    if usize::from(word(6)) != stub.len() {
        return Err("EXEPACK stub length mismatch".into());
    }
    let (ip, cs) = (word(0), word(2));
    let size = usize::from(word(12)) * 16;
    if reloc::linear(cs, ip) >= size {
        return Err(format!(
            "EXEPACK entry {cs:04x}:{ip:04x} outside expanded image"
        ));
    }
    // Stub code sizes vary. The relocation counts immediately follow the
    // DOS write-error message and must consume the rest of the declared stub.
    let message = message.ok_or("unrecognized EXEPACK stub")?;
    let relocs = relocations(&body[message + MESSAGE.len()..], size)?;
    let code = decompress(packed, size)?;
    exe.sp = word(8);
    exe.ss = word(10);
    exe.image = Image {
        code,
        cs,
        ip,
        relocs,
    };
    Ok(())
}

fn relocations(mut table: &[u8], size: usize) -> Result<BTreeSet<usize>, String> {
    let mut relocs = BTreeSet::new();
    let mut word = || -> Result<usize, &'static str> {
        let (&bytes, rest) = table
            .split_first_chunk()
            .ok_or("truncated EXEPACK relocation table")?;
        table = rest;
        Ok(usize::from(u16::from_le_bytes(bytes)))
    };
    for block in 0..16 {
        for _ in 0..word()? {
            let at = block * 0x10000 + word()?;
            if at + 2 > size {
                return Err(format!(
                    "EXEPACK relocation at {at:#x} outside expanded image"
                ));
            }
            if !relocs.insert(at) {
                return Err(format!("duplicate EXEPACK relocation at {at:#x}"));
            }
        }
    }
    if !table.is_empty() {
        return Err("EXEPACK relocation table length mismatch".into());
    }
    Ok(relocs)
}

fn decompress(mut src: &[u8], size: usize) -> Result<Vec<u8>, String> {
    // The last paragraph ends with the first command and up to 15 FF bytes.
    let padding = src
        .iter()
        .rev()
        .take(15)
        .take_while(|&&b| b == 0xff)
        .count();
    src = &src[..src.len() - padding];
    let mut code = vec![0; size];
    let mut dst = size;
    loop {
        let (rest, &[lo, hi, op]) = src.split_last_chunk().ok_or("truncated EXEPACK command")?;
        let n = usize::from(u16::from_le_bytes([lo, hi]));
        let start = dst.checked_sub(n).ok_or("EXEPACK output overrun")?;
        match op {
            0xb0 | 0xb1 => {
                let (&b, rest) = rest.split_last().ok_or("missing EXEPACK fill byte")?;
                code[start..dst].fill(b);
                src = rest;
            }
            0xb2 | 0xb3 => {
                let end = rest
                    .len()
                    .checked_sub(n)
                    .ok_or("truncated EXEPACK literal")?;
                code[start..dst].copy_from_slice(&rest[end..]);
                src = &rest[..end];
            }
            _ => return Err(format!("invalid EXEPACK command {op:#x}")),
        }
        dst = start;
        // The DOS stub works in place and cannot overwrite unread commands.
        if dst < src.len() {
            return Err("EXEPACK output overlaps unread input".into());
        }
        if op & 1 != 0 {
            break;
        }
    }
    if dst != src.len() {
        return Err("EXEPACK prefix length mismatch".into());
    }
    code[..dst].copy_from_slice(src);
    Ok(code)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn terminal_literal_and_bad_commands() {
        assert_eq!(decompress(&[4, 5, 6, 2, 0, 0xb3], 3).unwrap(), [4, 5, 6]);
        for bytes in [
            &[0xff; 16][..],
            &[1, 0, 0xb1],       // missing fill byte
            &[2, 0, 0xb3],       // missing literal
            &[5, 5, 0, 0xb1],    // destination underflow
            &[5, 4, 0, 0xb0],    // no last command
            &[5, 4, 0, 0xc1],    // unknown command
            &[5, 3, 0, 0xb1],    // prefix too short
            &[6, 5, 4, 0, 0xb1], // overwrites unread input
        ] {
            assert!(decompress(bytes, 4).is_err(), "{bytes:x?}");
        }
    }

    #[test]
    fn rejects_bad_fixup_counts_and_words() {
        assert!(relocations(&[0; 31], 16).is_err());
        assert!(relocations(&[0; 33], 16).is_err());
        let mut table = [0; 36];
        table[0] = 2;
        assert!(relocations(&table, 16).is_err()); // duplicate
        table[4] = 15;
        assert!(relocations(&table, 16).is_err()); // straddles the end
        table[4] = 14;
        assert_eq!(relocations(&table, 16).unwrap(), BTreeSet::from([0, 14]));
    }
}
