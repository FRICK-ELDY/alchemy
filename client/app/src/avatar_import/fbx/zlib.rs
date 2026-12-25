//! Bounded pure-Rust RFC 1950 (zlib) + RFC 1951 (DEFLATE) decompressor for FBX binary arrays.
//!
//! # Guarantees
//! - `#![forbid(unsafe_code)]`, zero external dependencies.
//! - Enforces `max_output_bytes` incrementally during inflation to stop zip bombs fail-closed.
//! - Verifies zlib header FCHECK, CM=8 (DEFLATE), FDICT=0, and trailing Adler-32 checksum.
//!
//! # Non-guarantees
//! - Streaming multi-chunk decompression or preset zlib dictionaries (`FDICT=1`).

#![forbid(unsafe_code)]

use super::FbxImportError;

const MAX_BITS: usize = 15;
const LENGTH_BASE: [u16; 29] = [
    3, 4, 5, 6, 7, 8, 9, 10, 11, 13, 15, 17, 19, 23, 27, 31, 35, 43, 51, 59, 67, 83, 99, 115, 131,
    163, 195, 227, 258,
];
const LENGTH_EXTRA: [u8; 29] = [
    0, 0, 0, 0, 0, 0, 0, 0, 1, 1, 1, 1, 2, 2, 2, 2, 3, 3, 3, 3, 4, 4, 4, 4, 5, 5, 5, 5, 0,
];
const DIST_BASE: [u16; 30] = [
    1, 2, 3, 4, 5, 7, 9, 13, 17, 25, 33, 49, 65, 97, 129, 193, 257, 385, 513, 769, 1025, 1537,
    2049, 3073, 4097, 6145, 8193, 12289, 16385, 24577,
];
const DIST_EXTRA: [u8; 30] = [
    0, 0, 0, 0, 1, 1, 2, 2, 3, 3, 4, 4, 5, 5, 6, 6, 7, 7, 8, 8, 9, 9, 10, 10, 11, 11, 12, 12, 13,
    13,
];
const CODE_LEN_ORDER: [usize; 19] = [
    16, 17, 18, 0, 8, 7, 9, 6, 10, 5, 11, 4, 12, 3, 13, 2, 14, 1, 15,
];

/// Decompress a zlib-wrapped DEFLATE stream with a hard upper bound on output bytes.
pub(super) fn decompress_zlib_bounded(
    input: &[u8],
    max_output_bytes: usize,
) -> Result<Vec<u8>, FbxImportError> {
    if input.len() < 6 {
        return Err(FbxImportError::InvalidCompressedStream);
    }
    let cmf = input[0];
    let flg = input[1];
    if (cmf & 0x0F) != 8 || (cmf >> 4) > 7 {
        return Err(FbxImportError::InvalidCompressedStream);
    }
    if ((u16::from(cmf) << 8) | u16::from(flg)) % 31 != 0 {
        return Err(FbxImportError::InvalidCompressedStream);
    }
    if (flg & 0x20) != 0 {
        // Preset dictionaries are not used by FBX and are rejected fail-closed.
        return Err(FbxImportError::InvalidCompressedStream);
    }

    let deflate_slice = &input[2..input.len() - 4];
    let mut reader = BitReader::new(deflate_slice);
    let mut out = Vec::new();

    loop {
        let bfinal = reader.read_bits(1)?;
        let btype = reader.read_bits(2)?;
        match btype {
            0 => inflate_stored(&mut reader, &mut out, max_output_bytes)?,
            1 => {
                let (lit_tree, dist_tree) = fixed_trees()?;
                inflate_huffman(
                    &mut reader,
                    &lit_tree,
                    &dist_tree,
                    &mut out,
                    max_output_bytes,
                )?;
            }
            2 => {
                let (lit_tree, dist_tree) = read_dynamic_trees(&mut reader)?;
                inflate_huffman(
                    &mut reader,
                    &lit_tree,
                    &dist_tree,
                    &mut out,
                    max_output_bytes,
                )?;
            }
            _ => return Err(FbxImportError::InvalidCompressedStream),
        }
        if bfinal == 1 {
            break;
        }
    }

    let expected_adler = u32::from_be_bytes([
        input[input.len() - 4],
        input[input.len() - 3],
        input[input.len() - 2],
        input[input.len() - 1],
    ]);
    if adler32(&out) != expected_adler {
        return Err(FbxImportError::InvalidCompressedStream);
    }
    Ok(out)
}

/// Compress raw bytes into a valid zlib stream using RFC 1951 stored blocks (used in tests).
#[cfg(test)]
pub(super) fn compress_zlib_stored(data: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(data.len() + 16);
    out.push(0x78); // CMF: DEFLATE, 32K window
    out.push(0x01); // FLG: FCHECK valid, no dict
    let mut offset = 0;
    loop {
        let remaining = data.len().saturating_sub(offset);
        let chunk_len = remaining.min(65535);
        let is_final = offset + chunk_len >= data.len();
        out.push(if is_final { 0x01 } else { 0x00 });
        let len16 = chunk_len as u16;
        out.extend_from_slice(&len16.to_le_bytes());
        out.extend_from_slice(&(!len16).to_le_bytes());
        out.extend_from_slice(&data[offset..offset + chunk_len]);
        offset += chunk_len;
        if is_final {
            break;
        }
    }
    out.extend_from_slice(&adler32(data).to_be_bytes());
    out
}

fn adler32(data: &[u8]) -> u32 {
    const MOD_ADLER: u32 = 65521;
    let mut a: u32 = 1;
    let mut b: u32 = 0;
    for &byte in data {
        a = (a + u32::from(byte)) % MOD_ADLER;
        b = (b + a) % MOD_ADLER;
    }
    (b << 16) | a
}

struct BitReader<'a> {
    data: &'a [u8],
    byte_pos: usize,
    bit_buf: u32,
    bit_count: u8,
}

impl<'a> BitReader<'a> {
    fn new(data: &'a [u8]) -> Self {
        Self {
            data,
            byte_pos: 0,
            bit_buf: 0,
            bit_count: 0,
        }
    }

    fn read_bits(&mut self, count: u8) -> Result<u32, FbxImportError> {
        while self.bit_count < count {
            let byte = *self
                .data
                .get(self.byte_pos)
                .ok_or(FbxImportError::InvalidCompressedStream)?;
            self.byte_pos += 1;
            self.bit_buf |= u32::from(byte) << self.bit_count;
            self.bit_count += 8;
        }
        let mask = (1u32 << count) - 1;
        let val = self.bit_buf & mask;
        self.bit_buf >>= count;
        self.bit_count -= count;
        Ok(val)
    }

    fn align_to_byte(&mut self) {
        let discard = self.bit_count % 8;
        if discard > 0 {
            self.bit_buf >>= discard;
            self.bit_count -= discard;
        }
    }

    fn read_aligned_u16(&mut self) -> Result<u16, FbxImportError> {
        let lo = self.read_bits(8)? as u16;
        let hi = self.read_bits(8)? as u16;
        Ok(lo | (hi << 8))
    }

    fn read_aligned_bytes(&mut self, len: usize, out: &mut Vec<u8>) -> Result<(), FbxImportError> {
        for _ in 0..len {
            let b = self.read_bits(8)? as u8;
            out.push(b);
        }
        Ok(())
    }
}

struct HuffmanTree {
    counts: [u16; MAX_BITS + 1],
    symbols: Vec<u16>,
}

impl HuffmanTree {
    fn from_lengths(lengths: &[u8]) -> Result<Self, FbxImportError> {
        let mut counts = [0u16; MAX_BITS + 1];
        for &len in lengths {
            let l = usize::from(len);
            if l > MAX_BITS {
                return Err(FbxImportError::InvalidCompressedStream);
            }
            if l > 0 {
                counts[l] = counts[l]
                    .checked_add(1)
                    .ok_or(FbxImportError::InvalidCompressedStream)?;
            }
        }
        let mut offsets = [0usize; MAX_BITS + 1];
        let mut total = 0usize;
        for bits in 1..=MAX_BITS {
            offsets[bits] = total;
            total += usize::from(counts[bits]);
        }
        let mut symbols = vec![0u16; total];
        for (sym, &len) in lengths.iter().enumerate() {
            let l = usize::from(len);
            if l > 0 {
                symbols[offsets[l]] = sym as u16;
                offsets[l] += 1;
            }
        }
        Ok(Self { counts, symbols })
    }

    fn decode(&self, reader: &mut BitReader<'_>) -> Result<u16, FbxImportError> {
        let mut code: i32 = 0;
        let mut first: i32 = 0;
        let mut index: usize = 0;
        for len in 1..=MAX_BITS {
            code |= reader.read_bits(1)? as i32;
            let count = i32::from(self.counts[len]);
            if code - count < first {
                let sym_idx = index + (code - first) as usize;
                return self
                    .symbols
                    .get(sym_idx)
                    .copied()
                    .ok_or(FbxImportError::InvalidCompressedStream);
            }
            index += count as usize;
            first = (first + count) << 1;
            code <<= 1;
        }
        Err(FbxImportError::InvalidCompressedStream)
    }
}

fn fixed_trees() -> Result<(HuffmanTree, HuffmanTree), FbxImportError> {
    let mut lit_lengths = [0u8; 288];
    for len in &mut lit_lengths[0..144] {
        *len = 8;
    }
    for len in &mut lit_lengths[144..256] {
        *len = 9;
    }
    for len in &mut lit_lengths[256..280] {
        *len = 7;
    }
    for len in &mut lit_lengths[280..288] {
        *len = 8;
    }
    let dist_lengths = [5u8; 32];
    Ok((
        HuffmanTree::from_lengths(&lit_lengths)?,
        HuffmanTree::from_lengths(&dist_lengths)?,
    ))
}

fn read_dynamic_trees(
    reader: &mut BitReader<'_>,
) -> Result<(HuffmanTree, HuffmanTree), FbxImportError> {
    let hlit = reader.read_bits(5)? as usize + 257;
    let hdist = reader.read_bits(5)? as usize + 1;
    let hclen = reader.read_bits(4)? as usize + 4;
    if hlit > 286 || hdist > 32 {
        return Err(FbxImportError::InvalidCompressedStream);
    }

    let mut cl_lengths = [0u8; 19];
    for &idx in CODE_LEN_ORDER.iter().take(hclen) {
        cl_lengths[idx] = reader.read_bits(3)? as u8;
    }
    let cl_tree = HuffmanTree::from_lengths(&cl_lengths)?;

    let total = hlit + hdist;
    let mut lengths = Vec::with_capacity(total);
    while lengths.len() < total {
        let sym = cl_tree.decode(reader)?;
        match sym {
            0..=15 => lengths.push(sym as u8),
            16 => {
                let prev = *lengths
                    .last()
                    .ok_or(FbxImportError::InvalidCompressedStream)?;
                let repeat = reader.read_bits(2)? as usize + 3;
                if lengths.len() + repeat > total {
                    return Err(FbxImportError::InvalidCompressedStream);
                }
                lengths.resize(lengths.len() + repeat, prev);
            }
            17 => {
                let repeat = reader.read_bits(3)? as usize + 3;
                if lengths.len() + repeat > total {
                    return Err(FbxImportError::InvalidCompressedStream);
                }
                lengths.resize(lengths.len() + repeat, 0);
            }
            18 => {
                let repeat = reader.read_bits(7)? as usize + 11;
                if lengths.len() + repeat > total {
                    return Err(FbxImportError::InvalidCompressedStream);
                }
                lengths.resize(lengths.len() + repeat, 0);
            }
            _ => return Err(FbxImportError::InvalidCompressedStream),
        }
    }

    Ok((
        HuffmanTree::from_lengths(&lengths[..hlit])?,
        HuffmanTree::from_lengths(&lengths[hlit..])?,
    ))
}

fn inflate_stored(
    reader: &mut BitReader<'_>,
    out: &mut Vec<u8>,
    max_output_bytes: usize,
) -> Result<(), FbxImportError> {
    reader.align_to_byte();
    let len = reader.read_aligned_u16()?;
    let nlen = reader.read_aligned_u16()?;
    if len != !nlen {
        return Err(FbxImportError::InvalidCompressedStream);
    }
    let add = usize::from(len);
    if out.len().saturating_add(add) > max_output_bytes {
        return Err(FbxImportError::BudgetExceeded);
    }
    reader.read_aligned_bytes(add, out)
}

fn inflate_huffman(
    reader: &mut BitReader<'_>,
    lit_tree: &HuffmanTree,
    dist_tree: &HuffmanTree,
    out: &mut Vec<u8>,
    max_output_bytes: usize,
) -> Result<(), FbxImportError> {
    loop {
        let sym = lit_tree.decode(reader)?;
        match sym {
            0..=255 => {
                if out.len() >= max_output_bytes {
                    return Err(FbxImportError::BudgetExceeded);
                }
                out.push(sym as u8);
            }
            256 => return Ok(()),
            257..=285 => {
                let len_idx = usize::from(sym - 257);
                let length = usize::from(LENGTH_BASE[len_idx])
                    + reader.read_bits(LENGTH_EXTRA[len_idx])? as usize;
                let dist_sym = usize::from(dist_tree.decode(reader)?);
                if dist_sym >= DIST_BASE.len() {
                    return Err(FbxImportError::InvalidCompressedStream);
                }
                let distance = usize::from(DIST_BASE[dist_sym])
                    + reader.read_bits(DIST_EXTRA[dist_sym])? as usize;
                if distance == 0 || distance > out.len() {
                    return Err(FbxImportError::InvalidCompressedStream);
                }
                if out.len().saturating_add(length) > max_output_bytes {
                    return Err(FbxImportError::BudgetExceeded);
                }
                for _ in 0..length {
                    let b = out[out.len() - distance];
                    out.push(b);
                }
            }
            _ => return Err(FbxImportError::InvalidCompressedStream),
        }
    }
}
