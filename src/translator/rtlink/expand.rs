//! RTLink/Plus B59C streams. Bits are read most significant first. Literals,
//! lengths and the high bits of distances have independent adaptive prefix
//! codes. The order of ties and the order of tree edits are part of the format.

struct Bits<'a> {
    data: &'a [u8],
    pos: usize,
}

impl Bits<'_> {
    fn read(&mut self, n: usize) -> Result<usize, &'static str> {
        let mut value = 0;
        for _ in 0..n {
            let byte = self.data.get(self.pos / 8).ok_or("truncated bitstream")?;
            value = (value << 1) | usize::from((byte >> (7 - self.pos % 8)) & 1);
            self.pos += 1;
        }
        Ok(value)
    }
}

struct Table {
    width: usize,
    // Symbols ordered by increasing code length, with counts indexed by
    // length in bits. Initially only the escape (code 0) is defined.
    symbols: Vec<usize>,
    count: Vec<usize>,
    weight: Vec<usize>,
    interval: usize,
    remaining: usize,
    decay: usize,
    until_decay: usize,
    initial: (usize, usize),
}

impl Table {
    fn new(width: usize, depth: usize, interval: usize, decay: usize) -> Self {
        let mut count = vec![0; depth + 1];
        count[1] = 2;
        Self {
            width,
            symbols: vec![1 << width],
            count,
            weight: vec![0; (1 << width) + 1],
            interval,
            remaining: interval,
            decay,
            until_decay: decay,
            initial: (interval, decay),
        }
    }

    fn read(&mut self, bits: &mut Bits<'_>) -> Result<usize, &'static str> {
        // Shorter codes occupy the high end of the code space.
        let (mut value, mut first, mut index) = (0, 1, 0);
        for &n in &self.count[1..] {
            value = value * 2 + bits.read(1)?;
            first = first * 2 - n;
            if value < first {
                index += n;
                continue;
            }
            let &symbol = self
                .symbols
                .get(index + value - first)
                .ok_or("invalid prefix")?;
            self.weight[symbol] += 1;
            self.remaining -= 1;
            if self.remaining == 0 {
                self.rebuild()?;
            }
            if symbol != 1 << self.width {
                return Ok(symbol);
            }
            let new = bits.read(self.width)?;
            if self.symbols.contains(&new) {
                return Err("duplicate escaped symbol");
            }
            self.weight[new] = 1;
            self.symbols.push(new);
            // The first escape fills the spare leaf. After that, split the
            // deepest leaf which still has room for children.
            if self.symbols.len() > 2 {
                let limit = self.count.len() - 1;
                let i = self.count[..limit]
                    .iter()
                    .rposition(|&n| n != 0)
                    .ok_or("prefix tree full")?;
                self.count[i] -= 1;
                self.count[i + 1] += 2;
            }
            return Ok(new);
        }
        Err("invalid prefix")
    }

    fn rebuild(&mut self) -> Result<(), &'static str> {
        self.until_decay -= 1;
        if self.until_decay == 0 {
            for w in &mut self.weight {
                *w >>= 1;
            }
        }
        // Partition by highest set bit, swapping each qualifying symbol
        // into the front of the remaining suffix. A stable sort differs.
        let max = self.weight.iter().copied().max().unwrap_or(0);
        let mut next = 0;
        let mut threshold = 1 << max.max(1).ilog2();
        loop {
            let suffix = next..self.symbols.len();
            for i in suffix {
                if self.weight[self.symbols[i]] >= threshold {
                    self.symbols.swap(i, next);
                    next += 1;
                }
            }
            threshold >>= 1;
            if threshold < 2 {
                break;
            }
        }
        let mut changes = 0;
        while self.adjust() {
            changes += 1;
            if changes > self.count.len() * self.symbols.len() {
                return Err("prefix tree did not converge");
            }
        }
        if changes >= 16 {
            (self.interval, self.decay) = self.initial;
        } else if changes < 8 && self.decay > 1 {
            self.interval *= 2;
            self.decay >>= 1;
            self.until_decay >>= 1;
        }
        self.remaining = self.interval;
        if self.until_decay == 0 {
            self.until_decay = self.decay;
        }
        Ok(())
    }

    // Make one edit, then restart at the shortest code. Both edits preserve
    // the total number of leaves and the space covered by the prefix codes.
    fn adjust(&mut self) -> bool {
        let weight = |i: usize| self.weight[self.symbols[i]];
        let count = &mut self.count;
        let mut end = 0;
        for i in 1..count.len() - 1 {
            if count[i] == 0 {
                continue;
            }
            let start = end;
            end += count[i];
            // Shorten the first symbol at this depth at the expense of
            // the last two, or trade one short code for two longer ones.
            if count[i] >= 3 && weight(start) >= weight(end - 1) + weight(end - 2) {
                count[i - 1] += 1;
                count[i] -= 3;
                count[i + 1] += 2;
                return true;
            }
            let mut j_start = end + count[i + 1];
            let mut cost = 0;
            for j in i + 2..count.len() {
                if j_start >= self.symbols.len() {
                    break;
                }
                // The manager charges the leading weight at each intervening
                // depth, even when two consecutive depths share that index.
                cost += weight(j_start);
                if count[j] >= 2 && weight(end - 1) < cost + weight(j_start + 1) {
                    count[i] -= 1;
                    count[i + 1] += 2;
                    count[j - 1] += 1;
                    count[j] -= 2;
                    return true;
                }
                j_start += count[j];
            }
        }
        false
    }
}

pub(super) fn expand(data: &[u8], size: usize) -> Result<Vec<u8>, &'static str> {
    let mut bits = Bits { data, pos: 0 };
    if bits.read(16)? != 0xb59c || bits.read(16)? != 0x00ff {
        return Err("unsupported compressed header");
    }
    let interval = bits.read(12)?;
    let decay = bits.read(12)?;
    let low_bits = match bits.read(4)? {
        4 => 6,
        8 => 7,
        _ => return Err("invalid window size"),
    };
    if interval == 0 || decay == 0 {
        return Err("invalid prefix update interval");
    }
    let mut literals = Table::new(8, 16, interval, decay);
    let mut lengths = Table::new(6, 12, interval, decay);
    let mut distances = Table::new(6, 12, interval, decay);
    let mut out = Vec::new();
    loop {
        if bits.read(1)? == 0 {
            if out.len() == size {
                return Err("literal exceeds overlay");
            }
            out.push(literals.read(&mut bits)? as u8);
            continue;
        }
        let low = bits.read(low_bits)?;
        let offset = low | (distances.read(&mut bits)? << low_bits);
        if offset == 0 {
            break;
        }
        let length = lengths.read(&mut bits)?;
        if length == 0 || out.len() + length > size {
            return Err("invalid copy length");
        }
        // The initial dictionary is zero. A match can extend into bytes
        // being written by the very same match.
        for _ in 0..length {
            let byte = out.len().checked_sub(offset + 1).map_or(0, |p| out[p]);
            out.push(byte);
        }
    }
    // Sizes include paragraph padding. Do not treat unused bytes after
    // the last token as instructions, or overwrite them on a later load.
    if size - out.len() >= 16 || data.len() * 8 - bits.pos >= 128 {
        return Err("compressed extent mismatch");
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn stream(body: &str) -> Vec<u8> {
        let header = format!("{:016b}{:016b}{:012b}{:012b}0100", 0xb59c, 255, 64, 16);
        let bits: Vec<_> = header
            .bytes()
            .chain(body.bytes())
            .filter(|b| *b != b' ')
            .collect();
        let mut data = vec![0; bits.len().div_ceil(128) * 16];
        for (i, b) in bits.into_iter().enumerate() {
            data[i / 8] |= (b - b'0') << (7 - i % 8);
        }
        data
    }

    #[test]
    fn literals_overlapping_copy_and_zero_dictionary() {
        let packed = stream("0 0 01000001 0 0 01000010 1 000001 0 000000 0 001100 1 000000 1");
        assert_eq!(expand(&packed, 16).unwrap(), b"ABABABABABABAB");
        let zeros = stream("1 000011 0 000000 0 001000 1 000000 1");
        assert_eq!(expand(&zeros, 16).unwrap(), [0; 8]);
    }

    #[test]
    fn invalid_streams_fail_closed() {
        for bad in [
            "0 1",
            "0 0 01000001 0 0 01000001",
            "1 000001 0 000000 0 111111",
        ] {
            assert!(expand(&stream(bad), 16).is_err());
        }
        let packed = stream("1 000011 0 000000 0 001000 1 000000 1");
        for len in 0..11 {
            assert!(expand(&packed[..len], 16).is_err());
        }
        assert!(expand(&packed, 32).is_err());
    }

    #[test]
    fn prefix_rebalancing_and_decay() {
        let mut table = Table::new(6, 12, 64, 16);
        table.symbols = vec![64, 1, 2, 3];
        table.count[1..4].copy_from_slice(&[1, 1, 2]);
        table.weight.fill(1);
        table.rebuild().unwrap();
        assert_eq!(&table.count[1..4], &[0, 4, 0]);
        assert_eq!((table.interval, table.decay), (128, 8));
        table.weight[2] = 12;
        table.until_decay = 1;
        table.rebuild().unwrap();
        assert_eq!(table.weight[2], 6);
        assert_eq!(table.symbols[0], 2);
        assert_eq!(&table.count[1..4], &[1, 1, 2]);
    }
}
