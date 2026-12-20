use super::model::{ObjectHash, VcsObjectError, HASH_LEN};

pub(super) struct CborWriter {
    buf: Vec<u8>,
}

impl CborWriter {
    pub(super) fn new() -> Self {
        Self {
            buf: Vec::with_capacity(256),
        }
    }

    pub(super) fn into_bytes(self) -> Vec<u8> {
        self.buf
    }

    pub(super) fn write_uint(&mut self, v: u64) {
        self.write_head(0, v);
    }

    pub(super) fn write_bstr(&mut self, bytes: &[u8]) {
        self.write_head(2, bytes.len() as u64);
        self.buf.extend_from_slice(bytes);
    }

    pub(super) fn write_tstr(&mut self, s: &str) -> Result<(), VcsObjectError> {
        if s.len() > u32::MAX as usize {
            return Err(VcsObjectError::EncodeFailed("tstr too long"));
        }
        self.write_head(3, s.len() as u64);
        self.buf.extend_from_slice(s.as_bytes());
        Ok(())
    }

    pub(super) fn write_array_header(&mut self, len: usize) -> Result<(), VcsObjectError> {
        self.write_head(4, len as u64);
        Ok(())
    }

    pub(super) fn write_map_pairs(
        &mut self,
        pairs: &[(u64, Vec<u8>)],
    ) -> Result<(), VcsObjectError> {
        // Caller supplies ascending unique keys.
        for w in pairs.windows(2) {
            if w[0].0 >= w[1].0 {
                return Err(VcsObjectError::MapKeysOutOfOrder);
            }
        }
        self.write_head(5, pairs.len() as u64);
        for (k, v) in pairs {
            self.write_uint(*k);
            self.buf.extend_from_slice(v);
        }
        Ok(())
    }

    fn write_head(&mut self, major: u8, arg: u64) {
        let mt = major << 5;
        if arg <= 23 {
            self.buf.push(mt | (arg as u8));
        } else if arg <= u8::MAX as u64 {
            self.buf.push(mt | 24);
            self.buf.push(arg as u8);
        } else if arg <= u16::MAX as u64 {
            self.buf.push(mt | 25);
            self.buf.extend_from_slice(&(arg as u16).to_be_bytes());
        } else if arg <= u32::MAX as u64 {
            self.buf.push(mt | 26);
            self.buf.extend_from_slice(&(arg as u32).to_be_bytes());
        } else {
            self.buf.push(mt | 27);
            self.buf.extend_from_slice(&arg.to_be_bytes());
        }
    }
}

#[derive(Debug)]
pub(super) enum CborValue {
    Uint(u64),
    Bstr(Vec<u8>),
    Tstr(String),
    Array(Vec<CborValue>),
    Map(UintKeyMap),
}

pub(super) type UintKeyMap = std::collections::BTreeMap<u64, CborValue>;

impl CborValue {
    pub(super) fn as_uint(&self) -> Option<u64> {
        match self {
            Self::Uint(v) => Some(*v),
            _ => None,
        }
    }

    pub(super) fn as_bstr(&self) -> Result<&[u8], VcsObjectError> {
        match self {
            Self::Bstr(b) => Ok(b),
            _ => Err(VcsObjectError::UnexpectedType { expected: "bstr" }),
        }
    }

    pub(super) fn as_hash(&self) -> Result<ObjectHash, VcsObjectError> {
        let b = self.as_bstr()?;
        if b.len() != HASH_LEN {
            return Err(VcsObjectError::BadHashLen { len: b.len() });
        }
        let mut out = [0u8; HASH_LEN];
        out.copy_from_slice(b);
        Ok(out)
    }

    pub(super) fn as_tstr(&self) -> Result<&str, VcsObjectError> {
        match self {
            Self::Tstr(s) => Ok(s),
            _ => Err(VcsObjectError::UnexpectedType { expected: "tstr" }),
        }
    }

    pub(super) fn as_array(&self) -> Option<&[CborValue]> {
        match self {
            Self::Array(a) => Some(a),
            _ => None,
        }
    }

    pub(super) fn as_map(&self) -> Option<&UintKeyMap> {
        match self {
            Self::Map(m) => Some(m),
            _ => None,
        }
    }
}

pub(super) struct CborReader<'a> {
    data: &'a [u8],
    pos: usize,
}

impl<'a> CborReader<'a> {
    pub(super) fn new(data: &'a [u8]) -> Self {
        Self { data, pos: 0 }
    }

    pub(super) fn is_eof(&self) -> bool {
        self.pos >= self.data.len()
    }

    pub(super) fn read_uint_key_map(&mut self) -> Result<UintKeyMap, VcsObjectError> {
        match self.read_value()? {
            CborValue::Map(m) => Ok(m),
            _ => Err(VcsObjectError::UnexpectedType { expected: "map" }),
        }
    }

    fn remaining(&self) -> usize {
        self.data.len().saturating_sub(self.pos)
    }

    /// Bound a CBOR length/count arg by remaining bytes (`min_bytes_per` × n).
    /// bstr/tstr/array items need ≥1 byte; map entries need key+value ≥2 bytes.
    fn bounded_len(&self, arg: u64, min_bytes_per: usize) -> Result<usize, VcsObjectError> {
        let n = usize::try_from(arg).map_err(|_| VcsObjectError::LengthArgTooLarge { arg })?;
        let need = n
            .checked_mul(min_bytes_per)
            .ok_or(VcsObjectError::LengthArgTooLarge { arg })?;
        if need > self.remaining() {
            return Err(VcsObjectError::LengthArgTooLarge { arg });
        }
        Ok(n)
    }

    fn read_value(&mut self) -> Result<CborValue, VcsObjectError> {
        let (major, arg) = self.read_head()?;
        match major {
            0 => Ok(CborValue::Uint(arg)),
            // Alchemy profile (§6.5): negative integers forbidden.
            1 => Err(VcsObjectError::UnsupportedMajor { major: 1 }),
            2 => {
                let n = self.bounded_len(arg, 1)?;
                let bytes = self.read_exact(n)?;
                Ok(CborValue::Bstr(bytes.to_vec()))
            }
            3 => {
                let n = self.bounded_len(arg, 1)?;
                let bytes = self.read_exact(n)?;
                let s = std::str::from_utf8(bytes).map_err(|_| VcsObjectError::InvalidUtf8)?;
                Ok(CborValue::Tstr(s.to_string()))
            }
            4 => {
                let n = self.bounded_len(arg, 1)?;
                let mut items = Vec::with_capacity(n);
                for _ in 0..n {
                    items.push(self.read_value()?);
                }
                Ok(CborValue::Array(items))
            }
            5 => {
                let n = self.bounded_len(arg, 2)?;
                let mut map = UintKeyMap::new();
                let mut last_key: Option<u64> = None;
                for _ in 0..n {
                    let key_val = self.read_value()?;
                    let key = key_val.as_uint().ok_or(VcsObjectError::UnexpectedType {
                        expected: "uint map key",
                    })?;
                    if let Some(prev) = last_key {
                        if key <= prev {
                            return Err(VcsObjectError::MapKeysOutOfOrder);
                        }
                    }
                    last_key = Some(key);
                    let value = self.read_value()?;
                    if map.insert(key, value).is_some() {
                        return Err(VcsObjectError::DuplicateKey { key });
                    }
                }
                Ok(CborValue::Map(map))
            }
            other => Err(VcsObjectError::UnsupportedMajor { major: other }),
        }
    }

    fn read_head(&mut self) -> Result<(u8, u64), VcsObjectError> {
        if self.pos >= self.data.len() {
            return Err(VcsObjectError::UnexpectedEof);
        }
        let b = self.data[self.pos];
        self.pos += 1;
        let major = b >> 5;
        let ai = b & 0x1f;
        let arg = match ai {
            0..=23 => ai as u64,
            24 => {
                let x = self.read_exact(1)?[0] as u64;
                if x <= 23 {
                    return Err(VcsObjectError::NonCanonicalHead);
                }
                x
            }
            25 => {
                let raw = self.read_exact(2)?;
                let x = u16::from_be_bytes([raw[0], raw[1]]) as u64;
                if x <= u8::MAX as u64 {
                    return Err(VcsObjectError::NonCanonicalHead);
                }
                x
            }
            26 => {
                let raw = self.read_exact(4)?;
                let x = u32::from_be_bytes([raw[0], raw[1], raw[2], raw[3]]) as u64;
                if x <= u16::MAX as u64 {
                    return Err(VcsObjectError::NonCanonicalHead);
                }
                x
            }
            27 => {
                let raw = self.read_exact(8)?;
                let mut buf = [0u8; 8];
                buf.copy_from_slice(raw);
                let x = u64::from_be_bytes(buf);
                if x <= u32::MAX as u64 {
                    return Err(VcsObjectError::NonCanonicalHead);
                }
                x
            }
            _ => return Err(VcsObjectError::NonCanonicalHead), // indefinite / reserved
        };
        Ok((major, arg))
    }

    fn read_exact(&mut self, n: usize) -> Result<&'a [u8], VcsObjectError> {
        let end = self
            .pos
            .checked_add(n)
            .ok_or(VcsObjectError::UnexpectedEof)?;
        if end > self.data.len() {
            return Err(VcsObjectError::UnexpectedEof);
        }
        let slice = &self.data[self.pos..end];
        self.pos = end;
        Ok(slice)
    }
}
