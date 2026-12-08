//! Hashes, implemented with the standard library only.
//!
//! * QuickXorHash: OneDrive's content hash. Lets us compare a local file with the
//!   OneDrive copy without downloading it.
//! * SHA-1: only used to derive a stable state key from a file path.

use std::fs::File;
use std::io::{self, Read};
use std::path::Path;

/// OneDrive QuickXorHash (160-bit). Byte `i` of the input is XOR-ed in at bit
/// offset `(i * 11) % 160`; the input length is XOR-ed into the last 8 bytes.
pub struct QuickXor {
    data: [u8; 160], // input bytes folded by position modulo 160 (same bit offset)
    len: u64,
}

impl QuickXor {
    pub fn new() -> Self {
        QuickXor { data: [0; 160], len: 0 }
    }

    pub fn update(&mut self, input: &[u8]) {
        let mut pos = (self.len % 160) as usize;
        for &b in input {
            self.data[pos] ^= b;
            pos += 1;
            if pos == 160 {
                pos = 0;
            }
        }
        self.len += input.len() as u64;
    }

    pub fn finish(&self) -> [u8; 20] {
        let mut h = [0u8; 21];
        for (i, &b) in self.data.iter().enumerate() {
            let shift = (i * 11) % 160;
            let (byte, bit) = (shift / 8, shift % 8);
            let v = (b as u16) << bit;
            h[byte] ^= v as u8;
            h[byte + 1] ^= (v >> 8) as u8;
        }
        h[0] ^= h[20]; // bits that ran past the end wrap around
        let mut out = [0u8; 20];
        out.copy_from_slice(&h[..20]);
        for (i, b) in self.len.to_le_bytes().iter().enumerate() {
            out[12 + i] ^= b;
        }
        out
    }
}

#[cfg(test)]
pub fn quickxor_hex(data: &[u8]) -> String {
    let mut q = QuickXor::new();
    q.update(data);
    hex(&q.finish())
}

/// QuickXorHash of a file, as lowercase hex (the form rclone prints).
pub fn quickxor_file(path: &Path) -> io::Result<String> {
    let mut f = File::open(path)?;
    let mut q = QuickXor::new();
    let mut buf = vec![0u8; 64 * 1024];
    loop {
        let n = f.read(&mut buf)?;
        if n == 0 {
            break;
        }
        q.update(&buf[..n]);
    }
    Ok(hex(&q.finish()))
}

pub fn hex(bytes: &[u8]) -> String {
    const DIGITS: &[u8; 16] = b"0123456789abcdef";
    let mut s = String::with_capacity(bytes.len() * 2);
    for &b in bytes {
        s.push(DIGITS[(b >> 4) as usize] as char);
        s.push(DIGITS[(b & 15) as usize] as char);
    }
    s
}

/// SHA-1 (FIPS 180-4). Not used for security, only for naming state files.
pub fn sha1_hex(msg: &[u8]) -> String {
    let mut h: [u32; 5] = [0x67452301, 0xEFCDAB89, 0x98BADCFE, 0x10325476, 0xC3D2E1F0];
    let mut data = msg.to_vec();
    let bit_len = (msg.len() as u64).wrapping_mul(8);
    data.push(0x80);
    while data.len() % 64 != 56 {
        data.push(0);
    }
    data.extend_from_slice(&bit_len.to_be_bytes());

    for chunk in data.chunks(64) {
        let mut w = [0u32; 80];
        for i in 0..16 {
            w[i] = u32::from_be_bytes([chunk[4 * i], chunk[4 * i + 1], chunk[4 * i + 2], chunk[4 * i + 3]]);
        }
        for i in 16..80 {
            w[i] = (w[i - 3] ^ w[i - 8] ^ w[i - 14] ^ w[i - 16]).rotate_left(1);
        }
        let [mut a, mut b, mut c, mut d, mut e] = h;
        for (i, &wi) in w.iter().enumerate() {
            let (f, k) = match i {
                0..=19 => ((b & c) | (!b & d), 0x5A827999),
                20..=39 => (b ^ c ^ d, 0x6ED9EBA1),
                40..=59 => ((b & c) | (b & d) | (c & d), 0x8F1BBCDC),
                _ => (b ^ c ^ d, 0xCA62C1D6),
            };
            let t = a.rotate_left(5).wrapping_add(f).wrapping_add(e).wrapping_add(k).wrapping_add(wi);
            e = d;
            d = c;
            c = b.rotate_left(30);
            b = a;
            a = t;
        }
        for (x, y) in h.iter_mut().zip([a, b, c, d, e]) {
            *x = x.wrapping_add(y);
        }
    }
    let mut out = Vec::with_capacity(20);
    for x in h {
        out.extend_from_slice(&x.to_be_bytes());
    }
    hex(&out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sha1_known_vectors() {
        assert_eq!(sha1_hex(b""), "da39a3ee5e6b4b0d3255bfef95601890afd80709");
        assert_eq!(sha1_hex(b"abc"), "a9993e364706816aba3e25717850c26c9cd0d89d");
        assert_eq!(
            sha1_hex(b"abcdbcdecdefdefgefghfghighijhijkijkljklmklmnlmnomnopnopq"),
            "84983e441c3bd26ebaae4aa1f95129e5e54670f1"
        );
    }

    #[test]
    fn quickxor_matches_rclone() {
        // reference values from `rclone hashsum quickxor`
        assert_eq!(quickxor_hex(b""), "0000000000000000000000000000000000000000");
        assert_eq!(quickxor_hex(b"hello"), "6828031bd8f00600000000000500000000000000");
        let seq: Vec<u8> = (0..10).flat_map(|_| 0..=255u8).collect();
        assert_eq!(quickxor_hex(&seq), "000000000000000000000000000a000000000000");
    }

    #[test]
    fn quickxor_streaming_equals_one_shot() {
        let data: Vec<u8> = (0..5000u32).map(|i| (i * 31 % 251) as u8).collect();
        let mut q = QuickXor::new();
        for part in data.chunks(97) {
            q.update(part);
        }
        assert_eq!(hex(&q.finish()), quickxor_hex(&data));
    }
}
