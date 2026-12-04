//! SHA-256 (FIPS 180-4), small and dependency-free, for checking a downloaded update against the checksum in the update
//! file (`crate::app_install`). The app has no crypto dependency and this is the only hash it needs; the code is
//! checked against the published test vectors (see the tests below).
// TEST:sha256::tests (this file)

/// The 64 round constants: the first 32 bits of the fractional parts of the cube roots of the first 64 primes.
const K: [u32; 64] = [
    0x428a2f98, 0x71374491, 0xb5c0fbcf, 0xe9b5dba5, 0x3956c25b, 0x59f111f1, 0x923f82a4, 0xab1c5ed5,
    0xd807aa98, 0x12835b01, 0x243185be, 0x550c7dc3, 0x72be5d74, 0x80deb1fe, 0x9bdc06a7, 0xc19bf174,
    0xe49b69c1, 0xefbe4786, 0x0fc19dc6, 0x240ca1cc, 0x2de92c6f, 0x4a7484aa, 0x5cb0a9dc, 0x76f988da,
    0x983e5152, 0xa831c66d, 0xb00327c8, 0xbf597fc7, 0xc6e00bf3, 0xd5a79147, 0x06ca6351, 0x14292967,
    0x27b70a85, 0x2e1b2138, 0x4d2c6dfc, 0x53380d13, 0x650a7354, 0x766a0abb, 0x81c2c92e, 0x92722c85,
    0xa2bfe8a1, 0xa81a664b, 0xc24b8b70, 0xc76c51a3, 0xd192e819, 0xd6990624, 0xf40e3585, 0x106aa070,
    0x19a4c116, 0x1e376c08, 0x2748774c, 0x34b0bcb5, 0x391c0cb3, 0x4ed8aa4a, 0x5b9cca4f, 0x682e6ff3,
    0x748f82ee, 0x78a5636f, 0x84c87814, 0x8cc70208, 0x90befffa, 0xa4506ceb, 0xbef9a3f7, 0xc67178f2,
];

/// A running SHA-256: feed it bytes with [`Sha256::update`], then take the digest with [`Sha256::finish`].
pub struct Sha256 {
    /// The eight 32-bit words of the hash state.
    state: [u32; 8],
    /// The bytes of the last, not yet full, 64-byte block.
    block: [u8; 64],
    /// How many bytes of `block` are in use (0..64).
    used: usize,
    /// How many bytes have been fed in all (the padding writes it in bits).
    total: u64,
}

impl Default for Sha256 {
    fn default() -> Self {
        Self::new()
    }
}

impl Sha256 {
    /// Starts a new hash.
    pub fn new() -> Self {
        Self {
            // The first 32 bits of the fractional parts of the square roots of the first 8 primes.
            state: [
                0x6a09e667, 0xbb67ae85, 0x3c6ef372, 0xa54ff53a, 0x510e527f, 0x9b05688c, 0x1f83d9ab,
                0x5be0cd19,
            ],
            block: [0; 64],
            used: 0,
            total: 0,
        }
    }

    /// Feeds bytes into the hash. May be called any number of times with pieces of any size.
    ///
    /// # Parameters
    /// - `data`: the next bytes of the message.
    pub fn update(&mut self, mut data: &[u8]) {
        self.total = self.total.wrapping_add(data.len() as u64);
        // Top up a partly filled block first, then take whole blocks straight from the input.
        if self.used > 0 {
            let take = (64 - self.used).min(data.len());
            self.block[self.used..self.used + take].copy_from_slice(&data[..take]);
            self.used += take;
            data = &data[take..];
            if self.used == 64 {
                let block = self.block;
                self.compress(&block);
                self.used = 0;
            }
        }
        while data.len() >= 64 {
            let (block, rest) = data.split_at(64);
            self.compress(block.try_into().expect("a block is 64 bytes"));
            data = rest;
        }
        if !data.is_empty() {
            self.block[..data.len()].copy_from_slice(data);
            self.used = data.len();
        }
    }

    /// Ends the message and gives the digest.
    ///
    /// # Returns
    /// The 32 bytes of the SHA-256 digest.
    pub fn finish(mut self) -> [u8; 32] {
        let bits = self.total.wrapping_mul(8);
        // Padding: one 1 bit, zeros up to 56 bytes of the last block, then the length in bits (big endian).
        let mut pad = vec![0x80u8];
        let zeros = (119 - self.used) % 64;
        pad.extend(std::iter::repeat_n(0u8, zeros));
        pad.extend_from_slice(&bits.to_be_bytes());
        // `update` would count the padding as message bytes; the length is already fixed, so restore it afterwards.
        let total = self.total;
        self.update(&pad);
        self.total = total;
        debug_assert_eq!(self.used, 0, "the padding fills the last block exactly");
        let mut out = [0u8; 32];
        for (i, word) in self.state.iter().enumerate() {
            out[i * 4..i * 4 + 4].copy_from_slice(&word.to_be_bytes());
        }
        out
    }

    /// Mixes one 64-byte block into the state (the compression function).
    ///
    /// # Parameters
    /// - `block`: exactly 64 bytes of the padded message.
    fn compress(&mut self, block: &[u8; 64]) {
        // The message schedule: 16 words from the block, 48 more derived from them.
        let mut w = [0u32; 64];
        for (i, slot) in w.iter_mut().take(16).enumerate() {
            let at = i * 4;
            *slot = u32::from_be_bytes([block[at], block[at + 1], block[at + 2], block[at + 3]]);
        }
        for i in 16..64 {
            let s0 = w[i - 15].rotate_right(7) ^ w[i - 15].rotate_right(18) ^ (w[i - 15] >> 3);
            let s1 = w[i - 2].rotate_right(17) ^ w[i - 2].rotate_right(19) ^ (w[i - 2] >> 10);
            w[i] = w[i - 16]
                .wrapping_add(s0)
                .wrapping_add(w[i - 7])
                .wrapping_add(s1);
        }
        let [mut a, mut b, mut c, mut d, mut e, mut f, mut g, mut h] = self.state;
        for i in 0..64 {
            let big_s1 = e.rotate_right(6) ^ e.rotate_right(11) ^ e.rotate_right(25);
            let choose = (e & f) ^ (!e & g);
            let t1 = h
                .wrapping_add(big_s1)
                .wrapping_add(choose)
                .wrapping_add(K[i])
                .wrapping_add(w[i]);
            let big_s0 = a.rotate_right(2) ^ a.rotate_right(13) ^ a.rotate_right(22);
            let majority = (a & b) ^ (a & c) ^ (b & c);
            let t2 = big_s0.wrapping_add(majority);
            h = g;
            g = f;
            f = e;
            e = d.wrapping_add(t1);
            d = c;
            c = b;
            b = a;
            a = t1.wrapping_add(t2);
        }
        for (word, add) in self.state.iter_mut().zip([a, b, c, d, e, f, g, h]) {
            *word = word.wrapping_add(add);
        }
    }
}

/// The SHA-256 of a file, as 64 lowercase hexadecimal characters. Reads in pieces, so a large download needs no memory.
///
/// # Parameters
/// - `path`: the file.
///
/// # Returns
/// The hex digest, or the I/O error that stopped the reading.
pub fn file_hex(path: &std::path::Path) -> std::io::Result<String> {
    use std::io::Read;
    let mut file = std::fs::File::open(path)?;
    let mut hash = Sha256::new();
    let mut buffer = vec![0u8; 1 << 20];
    loop {
        let read = file.read(&mut buffer)?;
        if read == 0 {
            break;
        }
        hash.update(&buffer[..read]);
    }
    Ok(hex(&hash.finish()))
}

/// Writes bytes as lowercase hexadecimal.
///
/// # Parameters
/// - `bytes`: the bytes.
pub fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The SHA-256 of a byte string in one call.
    fn digest(data: &[u8]) -> String {
        let mut hash = Sha256::new();
        hash.update(data);
        hex(&hash.finish())
    }

    #[test]
    fn the_published_vectors_come_out() {
        assert_eq!(
            digest(b""),
            "e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855"
        );
        assert_eq!(
            digest(b"abc"),
            "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad"
        );
        // The 448-bit vector: the padding needs a second block.
        assert_eq!(
            digest(b"abcdbcdecdefdefgefghfghighijhijkijkljklmklmnlmnomnopnopq"),
            "248d6a61d20638b8e5c026930c3e6039a33ce45964ff2167f6ecedd419db06c1"
        );
        // The 896-bit vector.
        assert_eq!(
            digest(
                b"abcdefghbcdefghicdefghijdefghijkefghijklfghijklmghijklmnhijklmnoijklmnopjklmnopqklmnopqrlmnopqrsmnopqrstnopqrstu"
            ),
            "cf5b16a778af8380036ce59e7b0492370b249b11e8f07a51afac45037afee9d1"
        );
    }

    #[test]
    fn a_million_letters_a_come_out() {
        let mut hash = Sha256::new();
        for _ in 0..1000 {
            hash.update(&[b'a'; 1000]);
        }
        assert_eq!(
            hex(&hash.finish()),
            "cdc76e5c9914fb9281a1c7e284d73e67f1809a48a497200e046d39ccc7112cd0"
        );
    }

    #[test]
    fn pieces_of_any_size_give_the_same_answer() {
        let data: Vec<u8> = (0..1000u32).map(|i| (i * 7 + 3) as u8).collect();
        let whole = digest(&data);
        // Around the block size (63, 64, 65) and a few odd cuts: the buffering must not change the result.
        for cut in [1usize, 7, 55, 56, 63, 64, 65, 120, 128, 999] {
            let mut hash = Sha256::new();
            for piece in data.chunks(cut) {
                hash.update(piece);
            }
            assert_eq!(hex(&hash.finish()), whole, "pieces of {cut}");
        }
    }

    #[test]
    fn the_length_cases_around_the_padding_are_right() {
        // 55, 56 and 64 bytes are where the padding changes shape; compare with the system tool when it exists.
        for len in [55usize, 56, 57, 63, 64, 65] {
            let data = vec![b'x'; len];
            let ours = digest(&data);
            let dir =
                std::env::temp_dir().join(format!("dogr-sha256-{}-{len}", std::process::id()));
            std::fs::write(&dir, &data).unwrap();
            let theirs = std::process::Command::new("shasum")
                .args(["-a", "256"])
                .arg(&dir)
                .output();
            let _ = std::fs::remove_file(&dir);
            if let Ok(out) = theirs
                && out.status.success()
            {
                let text = String::from_utf8_lossy(&out.stdout);
                assert_eq!(text.split_whitespace().next(), Some(ours.as_str()), "{len}");
            }
        }
    }

    #[test]
    fn a_file_is_hashed_in_pieces() {
        let path = std::env::temp_dir().join(format!("dogr-sha256-file-{}", std::process::id()));
        std::fs::write(&path, b"abc").unwrap();
        let got = file_hex(&path).unwrap();
        let _ = std::fs::remove_file(&path);
        assert_eq!(
            got,
            "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad"
        );
        assert!(file_hex(std::path::Path::new("/nonexistent/dogr")).is_err());
    }
}
