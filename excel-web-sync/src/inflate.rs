//! DEFLATE decoder (RFC 1951), enough to read the parts of an .xlsx (zip) file.
//! Modelled on zlib's `puff.c`: small and simple rather than fast.

const MAX_BITS: usize = 15;

struct Bits<'a> {
    data: &'a [u8],
    pos: usize,
    buf: u32,
    cnt: u32,
}

impl<'a> Bits<'a> {
    fn bits(&mut self, need: u32) -> Option<u32> {
        let mut val = self.buf;
        while self.cnt < need {
            let b = *self.data.get(self.pos)? as u32;
            self.pos += 1;
            val |= b << self.cnt;
            self.cnt += 8;
        }
        self.buf = if need >= 32 { 0 } else { val >> need };
        self.cnt -= need;
        Some(if need >= 32 { val } else { val & ((1u32 << need) - 1) })
    }

    fn align(&mut self) {
        self.buf = 0;
        self.cnt = 0;
    }
}

struct Huffman {
    count: [u16; MAX_BITS + 1],
    symbol: Vec<u16>,
}

impl Huffman {
    /// Build canonical codes from code lengths. Rejects over-subscribed sets.
    fn new(lengths: &[u8]) -> Option<Huffman> {
        let mut count = [0u16; MAX_BITS + 1];
        for &l in lengths {
            count[l as usize] += 1;
        }
        let mut left: i32 = 1;
        for len in 1..=MAX_BITS {
            left <<= 1;
            left -= count[len] as i32;
            if left < 0 {
                return None;
            }
        }
        let mut offs = [0u16; MAX_BITS + 2];
        for len in 1..=MAX_BITS {
            offs[len + 1] = offs[len] + count[len];
        }
        let mut symbol = vec![0u16; lengths.len()];
        for (s, &l) in lengths.iter().enumerate() {
            if l != 0 {
                symbol[offs[l as usize] as usize] = s as u16;
                offs[l as usize] += 1;
            }
        }
        Some(Huffman { count, symbol })
    }

    fn decode(&self, s: &mut Bits) -> Option<u16> {
        let (mut code, mut first, mut index) = (0i32, 0i32, 0i32);
        for len in 1..=MAX_BITS {
            code |= s.bits(1)? as i32;
            let count = self.count[len] as i32;
            if code - count < first {
                return self.symbol.get((index + (code - first)) as usize).copied();
            }
            index += count;
            first += count;
            first <<= 1;
            code <<= 1;
        }
        None
    }
}

const LBASE: [u16; 29] = [
    3, 4, 5, 6, 7, 8, 9, 10, 11, 13, 15, 17, 19, 23, 27, 31, 35, 43, 51, 59, 67, 83, 99, 115, 131, 163, 195, 227, 258,
];
const LEXT: [u8; 29] = [0, 0, 0, 0, 0, 0, 0, 0, 1, 1, 1, 1, 2, 2, 2, 2, 3, 3, 3, 3, 4, 4, 4, 4, 5, 5, 5, 5, 0];
const DBASE: [u16; 30] = [
    1, 2, 3, 4, 5, 7, 9, 13, 17, 25, 33, 49, 65, 97, 129, 193, 257, 385, 513, 769, 1025, 1537, 2049, 3073, 4097,
    6145, 8193, 12289, 16385, 24577,
];
const DEXT: [u8; 30] = [0, 0, 0, 0, 1, 1, 2, 2, 3, 3, 4, 4, 5, 5, 6, 6, 7, 7, 8, 8, 9, 9, 10, 10, 11, 11, 12, 12, 13, 13];

fn codes(s: &mut Bits, out: &mut Vec<u8>, lit: &Huffman, dist: &Huffman) -> Option<()> {
    loop {
        let sym = lit.decode(s)?;
        match sym {
            0..=255 => out.push(sym as u8),
            256 => return Some(()),
            _ => {
                let i = (sym - 257) as usize;
                if i >= 29 {
                    return None;
                }
                let len = LBASE[i] as usize + s.bits(LEXT[i] as u32)? as usize;
                let d = dist.decode(s)? as usize;
                if d >= 30 {
                    return None;
                }
                let back = DBASE[d] as usize + s.bits(DEXT[d] as u32)? as usize;
                if back > out.len() {
                    return None;
                }
                let start = out.len() - back;
                for k in 0..len {
                    let b = out[start + k];
                    out.push(b);
                }
            }
        }
    }
}

fn fixed_tables() -> (Huffman, Huffman) {
    let mut l = [0u8; 288];
    for (i, v) in l.iter_mut().enumerate() {
        *v = match i {
            0..=143 => 8,
            144..=255 => 9,
            256..=279 => 7,
            _ => 8,
        };
    }
    (Huffman::new(&l).unwrap(), Huffman::new(&[5u8; 30]).unwrap())
}

fn dynamic_tables(s: &mut Bits) -> Option<(Huffman, Huffman)> {
    const ORDER: [usize; 19] = [16, 17, 18, 0, 8, 7, 9, 6, 10, 5, 11, 4, 12, 3, 13, 2, 14, 1, 15];
    let nlen = s.bits(5)? as usize + 257;
    let ndist = s.bits(5)? as usize + 1;
    let ncode = s.bits(4)? as usize + 4;
    if nlen > 286 || ndist > 30 {
        return None;
    }
    let mut cl = [0u8; 19];
    for &o in ORDER.iter().take(ncode) {
        cl[o] = s.bits(3)? as u8;
    }
    let clh = Huffman::new(&cl)?;
    let mut lengths = vec![0u8; nlen + ndist];
    let mut i = 0;
    while i < nlen + ndist {
        let sym = clh.decode(s)?;
        let (val, rep) = match sym {
            0..=15 => (sym as u8, 1),
            16 => (*lengths.get(i.checked_sub(1)?)?, 3 + s.bits(2)? as usize),
            17 => (0, 3 + s.bits(3)? as usize),
            18 => (0, 11 + s.bits(7)? as usize),
            _ => return None,
        };
        if i + rep > nlen + ndist {
            return None;
        }
        lengths[i..i + rep].fill(val);
        i += rep;
    }
    if lengths[256] == 0 {
        return None;
    }
    Some((Huffman::new(&lengths[..nlen])?, Huffman::new(&lengths[nlen..])?))
}

/// Decompress a raw DEFLATE stream. `None` if the data is malformed.
pub fn inflate(data: &[u8]) -> Option<Vec<u8>> {
    let mut s = Bits { data, pos: 0, buf: 0, cnt: 0 };
    let mut out = Vec::with_capacity(data.len() * 4);
    loop {
        let last = s.bits(1)?;
        match s.bits(2)? {
            0 => {
                s.align();
                let b = s.data.get(s.pos..s.pos + 4)?;
                let len = u16::from_le_bytes([b[0], b[1]]);
                let nlen = u16::from_le_bytes([b[2], b[3]]);
                if len != !nlen {
                    return None;
                }
                s.pos += 4;
                out.extend_from_slice(s.data.get(s.pos..s.pos + len as usize)?);
                s.pos += len as usize;
            }
            1 => {
                let (l, d) = fixed_tables();
                codes(&mut s, &mut out, &l, &d)?;
            }
            2 => {
                let (l, d) = dynamic_tables(&mut s)?;
                codes(&mut s, &mut out, &l, &d)?;
            }
            _ => return None,
        }
        if last == 1 {
            return Some(out);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::inflate;

    #[test]
    fn stored_block() {
        // final stored block holding "abc"
        let data = [0x01, 0x03, 0x00, 0xfc, 0xff, b'a', b'b', b'c'];
        assert_eq!(inflate(&data).unwrap(), b"abc");
    }

    #[test]
    fn fixed_block() {
        // zlib.compress(b"hello hello hello", 9)[2:-4]  (raw deflate, fixed Huffman)
        let data = [0xcb, 0x48, 0xcd, 0xc9, 0xc9, 0x57, 0xc8, 0x40, 0x90, 0x00];
        assert_eq!(inflate(&data).unwrap(), b"hello hello hello");
    }

    #[test]
    fn garbage_is_rejected_not_panicking() {
        assert!(inflate(&[0xff, 0xff, 0xff]).is_none());
        assert!(inflate(&[]).is_none());
    }
}
