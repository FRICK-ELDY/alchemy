//! Federated Asset URI (`alch://`) parser, canonicalizer, and fail-closed validator (s-814).
//!
//! Guarantees:
//! - Single wire specification shared across Rust (`protocol` / `shared-sim` / `host-server` /
//!   `client`) and Elixir (`World.AssetUri`) via `protocol/testdata/asset_uri_vectors.json`.
//! - Accepts only:
//!   - `""` (empty / unset)
//!   - `alch:///blob/<64-hex>` (default connected `assets-server`, portable)
//!   - `alch://<authority>/blob/<64-hex>` (explicit public DNS authority for federation)
//! - Fail-closed against SSRF / private-network leakage / ambiguous encoding: rejects non-ASCII,
//!   control chars, whitespace, `%`, `?`, `#`, `@`, `\`, ports, IPv4/IPv6 literals, single-label
//!   hosts, trailing dots, and reserved private TLDs (`local`, `localhost`, `internal`, `lan`,
//!   `home`, `arpa`, `intranet`, `corp`, `private`, `invalid`, `test`).
//! - Canonical form lowercases `authority` and `<64-hex>`.
//!
//! Non-guarantees:
//! - DNS resolution or verifying that a public DNS hostname does not point to a private IP at
//!   runtime (network boundary responsibility).
//! - Runtime resolution of `alch://[<authority>]/vcs/<repo_id>@<rev>` (syntax reserved for future
//!   waves; rejected here).

/// Maximum UTF-8 byte length for an `alch://` Asset URI wire field (s-814).
pub const MAX_ASSET_URI_BYTES: usize = 256;

/// Canonical scheme prefix for Alchemy Asset URIs (lowercase, RFC 3986).
pub const ASSET_URI_SCHEME_PREFIX: &str = "alch://";

const BLOB_PATH_PREFIX: &str = "/blob/";

/// Reserved / private top-level DNS labels forbidden as an Asset URI authority (SSRF defense).
const FORBIDDEN_AUTHORITY_TLDS: &[&str] = &[
    "local",
    "localhost",
    "internal",
    "lan",
    "home",
    "arpa",
    "intranet",
    "corp",
    "private",
    "invalid",
    "test",
];

/// Zero-allocation parsed view of a valid `alch://` Asset URI (s-814).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum AssetUriRef<'a> {
    /// Unset / empty URI (`""`).
    Empty,
    /// Content-addressed immutable CAS blob (`alch://[<authority>]/blob/<64-hex>`).
    Blob {
        /// Optional public DNS authority (`None` = connected `assets-server` default).
        authority: Option<&'a str>,
        /// 64-byte ASCII hex BLAKE3 digest slice from the input (may be mixed case prior to normalization).
        blake3_hex: &'a str,
    },
}

/// Fail-closed parse error for `alch://` Asset URIs.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AssetUriError {
    TooLong,
    InvalidChars,
    InvalidScheme,
    InvalidAuthority,
    UnsupportedResource,
    InvalidBlake3Hex,
}

impl core::fmt::Display for AssetUriError {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        let msg = match self {
            Self::TooLong => "asset URI exceeds MAX_ASSET_URI_BYTES",
            Self::InvalidChars => "asset URI contains forbidden characters",
            Self::InvalidScheme => "asset URI must start with lowercase `alch://`",
            Self::InvalidAuthority => "asset URI authority must be empty or a public DNS hostname",
            Self::UnsupportedResource => "asset URI resource path must be `/blob/<64-hex>`",
            Self::InvalidBlake3Hex => "asset URI blob digest must be 64 ASCII hex characters",
        };
        f.write_str(msg)
    }
}

impl std::error::Error for AssetUriError {}

/// Parse and validate an `alch://` Asset URI without allocating.
pub fn parse_asset_uri(input: &str) -> Result<AssetUriRef<'_>, AssetUriError> {
    if input.is_empty() {
        return Ok(AssetUriRef::Empty);
    }
    if input.len() > MAX_ASSET_URI_BYTES {
        return Err(AssetUriError::TooLong);
    }
    if !input
        .bytes()
        .all(|b| matches!(b, 0x21..=0x7E) && !matches!(b, b'?' | b'#' | b'@' | b'%' | b'\\'))
    {
        return Err(AssetUriError::InvalidChars);
    }
    let rest = input
        .strip_prefix(ASSET_URI_SCHEME_PREFIX)
        .ok_or(AssetUriError::InvalidScheme)?;
    let slash_idx = rest.find('/').ok_or(AssetUriError::UnsupportedResource)?;
    let authority_raw = &rest[..slash_idx];
    let path = &rest[slash_idx..];

    let authority = if authority_raw.is_empty() {
        None
    } else {
        if !is_valid_public_dns_authority(authority_raw) {
            return Err(AssetUriError::InvalidAuthority);
        }
        Some(authority_raw)
    };

    let digest = path
        .strip_prefix(BLOB_PATH_PREFIX)
        .ok_or(AssetUriError::UnsupportedResource)?;
    if digest.len() != 64 || !digest.bytes().all(|b| b.is_ascii_hexdigit()) {
        return Err(AssetUriError::InvalidBlake3Hex);
    }

    Ok(AssetUriRef::Blob {
        authority,
        blake3_hex: digest,
    })
}

/// True iff `authority` is a valid public DNS hostname without port, IP literal, or private TLD.
pub fn is_valid_public_dns_authority(authority: &str) -> bool {
    if authority.is_empty() || authority.len() > 253 {
        return false;
    }
    if authority.starts_with('.') || authority.ends_with('.') {
        return false;
    }
    let mut label_count = 0usize;
    let mut last_label = "";
    for label in authority.split('.') {
        if label.is_empty() || label.len() > 63 {
            return false;
        }
        let bytes = label.as_bytes();
        if bytes[0] == b'-' || bytes[bytes.len() - 1] == b'-' {
            return false;
        }
        if !bytes
            .iter()
            .all(|b| b.is_ascii_alphanumeric() || *b == b'-')
        {
            return false;
        }
        label_count += 1;
        last_label = label;
    }
    if label_count < 2 {
        return false;
    }
    // TLD must be >= 2 ASCII letters (rules out IPv4 literals and numeric TLDs).
    if last_label.len() < 2 || !last_label.bytes().all(|b| b.is_ascii_alphabetic()) {
        return false;
    }
    !FORBIDDEN_AUTHORITY_TLDS
        .iter()
        .any(|forbidden| last_label.eq_ignore_ascii_case(forbidden))
}

/// True iff `uri` is a valid `alch://` Asset URI (empty or valid blob URI).
#[inline]
pub fn is_valid_asset_uri(uri: &str) -> bool {
    parse_asset_uri(uri).is_ok()
}

#[inline]
fn push_ascii_lowercase(out: &mut String, s: &str) {
    for b in s.bytes() {
        out.push(b.to_ascii_lowercase() as char);
    }
}

/// Validate and canonicalize an `alch://` Asset URI (lowercases authority and 64-hex digest).
pub fn normalize_asset_uri(uri: &str) -> Option<String> {
    match parse_asset_uri(uri).ok()? {
        AssetUriRef::Empty => Some(String::new()),
        AssetUriRef::Blob {
            authority,
            blake3_hex,
        } => {
            let mut out = String::with_capacity(uri.len());
            out.push_str(ASSET_URI_SCHEME_PREFIX);
            if let Some(auth) = authority {
                push_ascii_lowercase(&mut out, auth);
            }
            out.push_str(BLOB_PATH_PREFIX);
            push_ascii_lowercase(&mut out, blake3_hex);
            Some(out)
        }
    }
}

/// Build a canonical relative `alch:///blob/<64-hex>` URI from a 64-hex BLAKE3 string.
pub fn format_relative_blob_uri(blake3_hex: &str) -> Option<String> {
    if blake3_hex.len() != 64 || !blake3_hex.bytes().all(|b| b.is_ascii_hexdigit()) {
        return None;
    }
    let mut out =
        String::with_capacity(ASSET_URI_SCHEME_PREFIX.len() + BLOB_PATH_PREFIX.len() + 64);
    out.push_str(ASSET_URI_SCHEME_PREFIX);
    out.push_str(BLOB_PATH_PREFIX);
    push_ascii_lowercase(&mut out, blake3_hex);
    Some(out)
}

/// Encode a validated, canonicalized Asset URI to UTF-8 wire bytes; `None` if invalid.
pub fn encode_asset_uri(uri: &str) -> Option<Vec<u8>> {
    normalize_asset_uri(uri).map(String::into_bytes)
}

/// Decode and validate an Asset URI from UTF-8 wire bytes, returning canonical form.
pub fn decode_asset_uri(bytes: &[u8]) -> Option<String> {
    if bytes.len() > MAX_ASSET_URI_BYTES {
        return None;
    }
    let s = core::str::from_utf8(bytes).ok()?;
    normalize_asset_uri(s)
}

/// Decode 64 ASCII hex chars into a 32-byte BLAKE3 digest without heap allocation.
pub fn decode_blake3_hex_32(hex: &str) -> Option<[u8; 32]> {
    let bytes = hex.as_bytes();
    if bytes.len() != 64 {
        return None;
    }
    let mut out = [0u8; 32];
    for (i, slot) in out.iter_mut().enumerate() {
        let hi = hex_nibble(bytes[i * 2])?;
        let lo = hex_nibble(bytes[i * 2 + 1])?;
        *slot = (hi << 4) | lo;
    }
    Some(out)
}

/// Encode a 32-byte BLAKE3 digest into lowercase 64-char ASCII hex.
pub fn encode_blake3_hex_32(digest: &[u8; 32]) -> String {
    const HEX: &[u8; 16] = b"0123456789abcdef";
    let mut out = String::with_capacity(64);
    for &b in digest {
        out.push(HEX[(b >> 4) as usize] as char);
        out.push(HEX[(b & 0x0F) as usize] as char);
    }
    out
}

/// Extract the 32-byte BLAKE3 digest from a valid blob Asset URI (`None` for empty or invalid).
#[inline]
pub fn asset_uri_blob_blake3_bytes(uri: &str) -> Option<[u8; 32]> {
    match parse_asset_uri(uri).ok()? {
        AssetUriRef::Empty => None,
        AssetUriRef::Blob { blake3_hex, .. } => decode_blake3_hex_32(blake3_hex),
    }
}

#[inline]
fn hex_nibble(b: u8) -> Option<u8> {
    match b {
        b'0'..=b'9' => Some(b - b'0'),
        b'a'..=b'f' => Some(b - b'a' + 10),
        b'A'..=b'F' => Some(b - b'A' + 10),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const VECTORS_JSON: &str = include_str!("../testdata/asset_uri_vectors.json");

    #[test]
    fn shared_json_vectors_match_parser_and_canonicalizer() {
        let root: serde_json::Value =
            serde_json::from_str(VECTORS_JSON).expect("valid asset_uri_vectors.json");
        assert_eq!(root["max_bytes"].as_u64(), Some(MAX_ASSET_URI_BYTES as u64));

        for case in root["valid"].as_array().expect("valid array") {
            let name = case["name"].as_str().unwrap();
            let input = case["input"].as_str().unwrap();
            let expected_canonical = case["canonical"].as_str().unwrap();
            let expected_kind = case["kind"].as_str().unwrap();
            let expected_authority = case["authority"].as_str();
            let expected_blake3 = case["blake3"].as_str();

            let parsed = parse_asset_uri(input)
                .unwrap_or_else(|e| panic!("valid case `{name}` failed: {e}"));
            let canonical = normalize_asset_uri(input)
                .unwrap_or_else(|| panic!("valid case `{name}` normalize failed"));
            assert_eq!(
                canonical, expected_canonical,
                "canonical mismatch for `{name}`"
            );
            assert_eq!(
                decode_asset_uri(input.as_bytes()).as_deref(),
                Some(expected_canonical),
                "decode mismatch for `{name}`"
            );

            match (expected_kind, parsed) {
                ("empty", AssetUriRef::Empty) => {
                    assert!(expected_authority.is_none());
                    assert!(expected_blake3.is_none());
                    assert_eq!(asset_uri_blob_blake3_bytes(input), None);
                }
                (
                    "blob",
                    AssetUriRef::Blob {
                        authority,
                        blake3_hex,
                    },
                ) => {
                    assert_eq!(
                        authority.map(|a| a.to_ascii_lowercase()).as_deref(),
                        expected_authority,
                        "authority mismatch for `{name}`"
                    );
                    assert_eq!(
                        blake3_hex.to_ascii_lowercase().as_str(),
                        expected_blake3.unwrap(),
                        "blake3 mismatch for `{name}`"
                    );
                    let raw = asset_uri_blob_blake3_bytes(input).expect("32-byte digest");
                    assert_eq!(encode_blake3_hex_32(&raw), expected_blake3.unwrap());
                }
                other => panic!("unexpected variant for `{name}`: {other:?}"),
            }
        }

        for case in root["invalid"].as_array().expect("invalid array") {
            let name = case["name"].as_str().unwrap();
            let input = case["input"].as_str().unwrap();
            assert!(
                parse_asset_uri(input).is_err(),
                "invalid case `{name}` (`{input}`) must fail closed"
            );
            assert!(
                normalize_asset_uri(input).is_none(),
                "invalid case `{name}` must not normalize"
            );
            assert!(
                decode_asset_uri(input.as_bytes()).is_none(),
                "invalid case `{name}` must not decode"
            );
        }
    }

    #[test]
    fn max_bytes_boundary_enforced() {
        let hex = "a".repeat(64);
        // "alch://" (7) + authority + "/blob/" (6) + hex (64) = 77 + authority.len()
        // Max authority that fits within 256 bytes is 179 bytes.
        let label60 = "a".repeat(60);
        let auth_179 = format!("{label60}.{label60}.{}.org", "b".repeat(53));
        assert_eq!(auth_179.len(), 179);
        let uri_256 = format!("alch://{auth_179}/blob/{hex}");
        assert_eq!(uri_256.len(), MAX_ASSET_URI_BYTES);
        assert!(parse_asset_uri(&uri_256).is_ok());

        let auth_180 = format!("{label60}.{label60}.{}.org", "b".repeat(54));
        assert_eq!(auth_180.len(), 180);
        let uri_257 = format!("alch://{auth_180}/blob/{hex}");
        assert_eq!(uri_257.len(), MAX_ASSET_URI_BYTES + 1);
        assert_eq!(parse_asset_uri(&uri_257), Err(AssetUriError::TooLong));
    }

    #[test]
    fn format_relative_blob_uri_roundtrips() {
        let hex = "FA24848FA7B971718CE6E8DC9BD2D211808FD64E4DDF555FEB66D4F82EE1E72A";
        let uri = format_relative_blob_uri(hex).expect("valid hex");
        assert_eq!(
            uri,
            "alch:///blob/fa24848fa7b971718ce6e8dc9bd2d211808fd64e4ddf555feb66d4f82ee1e72a"
        );
        assert!(is_valid_asset_uri(&uri));
        assert!(format_relative_blob_uri("short").is_none());
    }
}
