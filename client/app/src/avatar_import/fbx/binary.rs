//! Pure-Rust FBX binary (v7100–v7700) node tree parser (s-1157).
//!
//! # Guarantees
//! - `#![forbid(unsafe_code)]`, zero external crates.
//! - Enforces hard bounds on node nesting depth (`MAX_FBX_DEPTH = 32`), total node count
//!   (`MAX_FBX_NODES = 65_536`), and expanded payload bytes via [`AssetDecodeBudget`].
//! - Rejects truncated headers, out-of-bounds offsets, invalid array encodings, and oversized
//!   compressed streams fail-closed.

#![forbid(unsafe_code)]

use crate::asset_decode_budget::AssetDecodeBudget;

use super::zlib::decompress_zlib_bounded;
use super::FbxImportError;

const FBX_BINARY_MAGIC: &[u8; 23] = b"Kaydara FBX Binary  \0\x1a\0";
const FBX_HEADER_BYTES: usize = 27;
const MIN_FBX_VERSION: u32 = 7100;
const MAX_FBX_VERSION: u32 = 7700;
const MAX_FBX_DEPTH: usize = 32;
const MAX_FBX_NODES: usize = 65_536;

/// Parsed FBX binary document.
#[derive(Debug)]
pub(super) struct FbxDocument {
    pub children: Vec<FbxNode>,
}

/// A single FBX binary node.
#[derive(Debug)]
pub(super) struct FbxNode {
    pub name: String,
    pub properties: Vec<FbxProperty>,
    pub children: Vec<FbxNode>,
}

impl FbxNode {
    pub(super) fn child(&self, name: &str) -> Option<&FbxNode> {
        self.children.iter().find(|c| c.name == name)
    }

    pub(super) fn children_named<'a>(&'a self, name: &'a str) -> impl Iterator<Item = &'a FbxNode> {
        self.children.iter().filter(move |c| c.name == name)
    }
}

/// Typed FBX property value.
#[derive(Debug)]
pub(super) enum FbxProperty {
    Bool,
    I16(i16),
    I32(i32),
    I64(i64),
    F32(f32),
    F64(f64),
    String(String),
    Raw(Vec<u8>),
    I32Array(Vec<i32>),
    I64Array(#[allow(dead_code)] Vec<i64>),
    F32Array(Vec<f32>),
    F64Array(Vec<f64>),
}

impl FbxProperty {
    pub(super) fn as_i64(&self) -> Option<i64> {
        match self {
            Self::I64(v) => Some(*v),
            Self::I32(v) => Some(i64::from(*v)),
            Self::I16(v) => Some(i64::from(*v)),
            _ => None,
        }
    }

    pub(super) fn as_f64(&self) -> Option<f64> {
        match self {
            Self::F64(v) => Some(*v),
            Self::F32(v) => Some(f64::from(*v)),
            Self::I32(v) => Some(f64::from(*v)),
            Self::I64(v) => Some(*v as f64),
            _ => None,
        }
    }

    pub(super) fn as_str(&self) -> Option<&str> {
        match self {
            Self::String(s) => Some(s.as_str()),
            _ => None,
        }
    }

    pub(super) fn as_raw(&self) -> Option<&[u8]> {
        match self {
            Self::Raw(b) => Some(b.as_slice()),
            _ => None,
        }
    }

    pub(super) fn as_i32_slice(&self) -> Option<&[i32]> {
        match self {
            Self::I32Array(v) => Some(v.as_slice()),
            _ => None,
        }
    }

    pub(super) fn as_f64_vec(&self) -> Option<Vec<f64>> {
        match self {
            Self::F64Array(v) => Some(v.clone()),
            Self::F32Array(v) => Some(v.iter().map(|&x| f64::from(x)).collect()),
            _ => None,
        }
    }
}

/// Validate the 27-byte FBX binary header and return the FBX format version.
pub fn validate_fbx_header(bytes: &[u8]) -> Result<u32, FbxImportError> {
    if bytes.len() < FBX_HEADER_BYTES || &bytes[..23] != FBX_BINARY_MAGIC {
        return Err(FbxImportError::InvalidHeader);
    }
    let version = u32::from_le_bytes([bytes[23], bytes[24], bytes[25], bytes[26]]);
    if !(MIN_FBX_VERSION..=MAX_FBX_VERSION).contains(&version) {
        return Err(FbxImportError::UnsupportedVersion(version));
    }
    Ok(version)
}

/// Parse an FBX binary byte slice into an [`FbxDocument`] under `budget`.
pub(super) fn parse_fbx_binary(
    bytes: &[u8],
    budget: &mut AssetDecodeBudget,
) -> Result<FbxDocument, FbxImportError> {
    let version = validate_fbx_header(bytes)?;
    let is_64bit = version >= 7500;
    let mut cursor = FBX_HEADER_BYTES;
    let mut node_count = 0usize;
    let mut children = Vec::new();

    while cursor < bytes.len() {
        let Some(node) = parse_node(
            bytes,
            &mut cursor,
            bytes.len(),
            is_64bit,
            0,
            &mut node_count,
            budget,
        )?
        else {
            break;
        };
        children.push(node);
    }

    Ok(FbxDocument { children })
}

fn parse_node(
    bytes: &[u8],
    cursor: &mut usize,
    parent_end: usize,
    is_64bit: bool,
    depth: usize,
    node_count: &mut usize,
    budget: &mut AssetDecodeBudget,
) -> Result<Option<FbxNode>, FbxImportError> {
    if depth > MAX_FBX_DEPTH {
        return Err(FbxImportError::BudgetExceeded);
    }
    let header_len = if is_64bit { 25 } else { 13 };
    if cursor.saturating_add(header_len) > parent_end {
        return Err(FbxImportError::MalformedBinary);
    }

    let (end_offset, num_properties, property_list_len) = if is_64bit {
        let end = u64_to_usize(read_u64(bytes, cursor)?)?;
        let num = u64_to_usize(read_u64(bytes, cursor)?)?;
        let prop_len = u64_to_usize(read_u64(bytes, cursor)?)?;
        (end, num, prop_len)
    } else {
        let end = u32_to_usize(read_u32(bytes, cursor)?)?;
        let num = u32_to_usize(read_u32(bytes, cursor)?)?;
        let prop_len = u32_to_usize(read_u32(bytes, cursor)?)?;
        (end, num, prop_len)
    };
    let name_len = usize::from(read_u8(bytes, cursor)?);

    // Null sentinel record terminates the current sibling list.
    if end_offset == 0 && num_properties == 0 && property_list_len == 0 && name_len == 0 {
        return Ok(None);
    }

    *node_count += 1;
    if *node_count > MAX_FBX_NODES {
        return Err(FbxImportError::BudgetExceeded);
    }

    if end_offset > parent_end || end_offset < cursor.saturating_add(name_len) {
        return Err(FbxImportError::MalformedBinary);
    }

    let name_bytes = &bytes[*cursor..*cursor + name_len];
    *cursor += name_len;
    let name = std::str::from_utf8(name_bytes)
        .map_err(|_| FbxImportError::MalformedBinary)?
        .to_string();

    let props_end = cursor
        .checked_add(property_list_len)
        .ok_or(FbxImportError::MalformedBinary)?;
    if props_end > end_offset {
        return Err(FbxImportError::MalformedBinary);
    }

    let mut properties = Vec::with_capacity(num_properties.min(64));
    for _ in 0..num_properties {
        budget
            .add_expanded_bytes(std::mem::size_of::<FbxProperty>())
            .map_err(|_| FbxImportError::BudgetExceeded)?;
        let prop = parse_property(bytes, cursor, props_end, budget)?;
        properties.push(prop);
    }
    if *cursor != props_end {
        return Err(FbxImportError::MalformedBinary);
    }

    let mut children = Vec::new();
    let sentinel_len = header_len;
    while *cursor < end_offset {
        if end_offset - *cursor < sentinel_len {
            return Err(FbxImportError::MalformedBinary);
        }
        let Some(child) = parse_node(
            bytes,
            cursor,
            end_offset,
            is_64bit,
            depth + 1,
            node_count,
            budget,
        )?
        else {
            break;
        };
        children.push(child);
    }
    *cursor = end_offset;

    Ok(Some(FbxNode {
        name,
        properties,
        children,
    }))
}

fn parse_property(
    bytes: &[u8],
    cursor: &mut usize,
    limit: usize,
    budget: &mut AssetDecodeBudget,
) -> Result<FbxProperty, FbxImportError> {
    if *cursor >= limit {
        return Err(FbxImportError::MalformedBinary);
    }
    let tag = read_u8(bytes, cursor)?;
    match tag {
        b'C' => {
            let _ = read_u8_bounded(bytes, cursor, limit)?;
            Ok(FbxProperty::Bool)
        }
        b'Y' => {
            let b = read_slice(bytes, cursor, 2, limit)?;
            Ok(FbxProperty::I16(i16::from_le_bytes([b[0], b[1]])))
        }
        b'I' => {
            let b = read_slice(bytes, cursor, 4, limit)?;
            Ok(FbxProperty::I32(i32::from_le_bytes([
                b[0], b[1], b[2], b[3],
            ])))
        }
        b'L' => {
            let b = read_slice(bytes, cursor, 8, limit)?;
            Ok(FbxProperty::I64(i64::from_le_bytes([
                b[0], b[1], b[2], b[3], b[4], b[5], b[6], b[7],
            ])))
        }
        b'F' => {
            let b = read_slice(bytes, cursor, 4, limit)?;
            Ok(FbxProperty::F32(f32::from_le_bytes([
                b[0], b[1], b[2], b[3],
            ])))
        }
        b'D' => {
            let b = read_slice(bytes, cursor, 8, limit)?;
            Ok(FbxProperty::F64(f64::from_le_bytes([
                b[0], b[1], b[2], b[3], b[4], b[5], b[6], b[7],
            ])))
        }
        b'S' => {
            let len = u32_to_usize(read_u32_bounded(bytes, cursor, limit)?)?;
            budget
                .add_expanded_bytes(len)
                .map_err(|_| FbxImportError::BudgetExceeded)?;
            let b = read_slice(bytes, cursor, len, limit)?;
            let s = String::from_utf8_lossy(b).into_owned();
            Ok(FbxProperty::String(s))
        }
        b'R' => {
            let len = u32_to_usize(read_u32_bounded(bytes, cursor, limit)?)?;
            budget
                .add_expanded_bytes(len)
                .map_err(|_| FbxImportError::BudgetExceeded)?;
            let b = read_slice(bytes, cursor, len, limit)?;
            Ok(FbxProperty::Raw(b.to_vec()))
        }
        b'i' => {
            let raw = read_array_bytes(bytes, cursor, limit, 4, budget)?;
            let vals = raw
                .as_chunks::<4>()
                .0
                .iter()
                .map(|c| i32::from_le_bytes(*c))
                .collect();
            Ok(FbxProperty::I32Array(vals))
        }
        b'f' => {
            let raw = read_array_bytes(bytes, cursor, limit, 4, budget)?;
            let vals = raw
                .as_chunks::<4>()
                .0
                .iter()
                .map(|c| f32::from_le_bytes(*c))
                .collect();
            Ok(FbxProperty::F32Array(vals))
        }
        b'd' => {
            let raw = read_array_bytes(bytes, cursor, limit, 8, budget)?;
            let vals = raw
                .as_chunks::<8>()
                .0
                .iter()
                .map(|c| f64::from_le_bytes(*c))
                .collect();
            Ok(FbxProperty::F64Array(vals))
        }
        b'l' => {
            let raw = read_array_bytes(bytes, cursor, limit, 8, budget)?;
            let vals = raw
                .as_chunks::<8>()
                .0
                .iter()
                .map(|c| i64::from_le_bytes(*c))
                .collect();
            Ok(FbxProperty::I64Array(vals))
        }
        b'b' => {
            let raw = read_array_bytes(bytes, cursor, limit, 1, budget)?;
            Ok(FbxProperty::Raw(raw))
        }
        _ => Err(FbxImportError::MalformedBinary),
    }
}

fn read_array_bytes(
    bytes: &[u8],
    cursor: &mut usize,
    limit: usize,
    elem_size: usize,
    budget: &mut AssetDecodeBudget,
) -> Result<Vec<u8>, FbxImportError> {
    let array_len = u32_to_usize(read_u32_bounded(bytes, cursor, limit)?)?;
    let encoding = read_u32_bounded(bytes, cursor, limit)?;
    let compressed_len = u32_to_usize(read_u32_bounded(bytes, cursor, limit)?)?;
    let expected_bytes = array_len
        .checked_mul(elem_size)
        .ok_or(FbxImportError::BudgetExceeded)?;
    budget
        .add_expanded_bytes(expected_bytes)
        .map_err(|_| FbxImportError::BudgetExceeded)?;
    let payload = read_slice(bytes, cursor, compressed_len, limit)?;
    match encoding {
        0 => {
            if payload.len() != expected_bytes {
                return Err(FbxImportError::MalformedBinary);
            }
            Ok(payload.to_vec())
        }
        1 => {
            let decoded = decompress_zlib_bounded(payload, expected_bytes)?;
            if decoded.len() != expected_bytes {
                return Err(FbxImportError::InvalidCompressedStream);
            }
            Ok(decoded)
        }
        _ => Err(FbxImportError::MalformedBinary),
    }
}

fn read_u8(bytes: &[u8], cursor: &mut usize) -> Result<u8, FbxImportError> {
    let v = *bytes.get(*cursor).ok_or(FbxImportError::MalformedBinary)?;
    *cursor += 1;
    Ok(v)
}

fn read_u8_bounded(bytes: &[u8], cursor: &mut usize, limit: usize) -> Result<u8, FbxImportError> {
    if *cursor >= limit {
        return Err(FbxImportError::MalformedBinary);
    }
    read_u8(bytes, cursor)
}

fn read_u32(bytes: &[u8], cursor: &mut usize) -> Result<u32, FbxImportError> {
    let end = cursor
        .checked_add(4)
        .ok_or(FbxImportError::MalformedBinary)?;
    let b = bytes
        .get(*cursor..end)
        .ok_or(FbxImportError::MalformedBinary)?;
    *cursor = end;
    Ok(u32::from_le_bytes([b[0], b[1], b[2], b[3]]))
}

fn read_u32_bounded(bytes: &[u8], cursor: &mut usize, limit: usize) -> Result<u32, FbxImportError> {
    let b = read_slice(bytes, cursor, 4, limit)?;
    Ok(u32::from_le_bytes([b[0], b[1], b[2], b[3]]))
}

fn read_u64(bytes: &[u8], cursor: &mut usize) -> Result<u64, FbxImportError> {
    let end = cursor
        .checked_add(8)
        .ok_or(FbxImportError::MalformedBinary)?;
    let b = bytes
        .get(*cursor..end)
        .ok_or(FbxImportError::MalformedBinary)?;
    *cursor = end;
    Ok(u64::from_le_bytes([
        b[0], b[1], b[2], b[3], b[4], b[5], b[6], b[7],
    ]))
}

fn u32_to_usize(v: u32) -> Result<usize, FbxImportError> {
    usize::try_from(v).map_err(|_| FbxImportError::MalformedBinary)
}

fn u64_to_usize(v: u64) -> Result<usize, FbxImportError> {
    usize::try_from(v).map_err(|_| FbxImportError::MalformedBinary)
}

fn read_slice<'a>(
    bytes: &'a [u8],
    cursor: &mut usize,
    len: usize,
    limit: usize,
) -> Result<&'a [u8], FbxImportError> {
    let end = cursor
        .checked_add(len)
        .ok_or(FbxImportError::MalformedBinary)?;
    if end > limit || end > bytes.len() {
        return Err(FbxImportError::MalformedBinary);
    }
    let slice = &bytes[*cursor..end];
    *cursor = end;
    Ok(slice)
}
