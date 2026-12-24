//! Lazy catalog thumbnail URI gate, bounded HTTP fetch, and safe PNG decode (s-992).
//!
//! Guarantees:
//! - Only `alch://[authority]/blob/<64-hex>` URIs whose authority is omitted or matches the
//!   connected `assets_url` host (via [`super::asset_uri_authority_allowed`]) are ever fetched.
//!   Arbitrary external URLs (`http://`, `https://`, `data:`, foreign `alch://` hosts, etc.) are
//!   rejected fail-closed with zero HTTP requests.
//! - Downloaded payloads are bounded to [`THUMBNAIL_MAX_INPUT_BYTES`] at read time, verified
//!   against the URI's `blake3` digest, and checked against [`THUMBNAIL_MAX_SOURCE_EDGE`] and
//!   [`THUMBNAIL_MAX_SOURCE_PIXELS`] *before* pixel buffer allocation / decoding.
//! - Decoded images are center-cropped and resampled into a fixed
//!   [`THUMBNAIL_TILE_SIZE`] × [`THUMBNAIL_TILE_SIZE`] RGBA8 tile (`16 KiB`).
//!
//! Non-guarantees:
//! - Arbitrary external URL fetching, animated PNG playback, JPEG/WebP decoding, or
//!   unauthenticated thumbnail fetches before sign-in.

use std::io::{Cursor, Read};
use std::time::Duration;

use crate::mesh::verify_blake3;

use super::asset_uri_authority_allowed;

/// Maximum compressed thumbnail payload size accepted from `assets-server` (512 KiB).
pub(crate) const THUMBNAIL_MAX_INPUT_BYTES: usize = 512 * 1024;
/// Maximum width or height accepted in a thumbnail PNG header (pixels).
pub(crate) const THUMBNAIL_MAX_SOURCE_EDGE: u32 = 1024;
/// Maximum total pixel count (`width * height`) accepted in a thumbnail PNG header.
pub(crate) const THUMBNAIL_MAX_SOURCE_PIXELS: u64 = 1024 * 1024;
/// Fixed output tile edge length (64 × 64 RGBA8 = 16 KiB per tile).
pub(crate) const THUMBNAIL_TILE_SIZE: u32 = 64;
/// Exact byte length of one decoded RGBA8 thumbnail tile.
pub(crate) const THUMBNAIL_TILE_RGBA_BYTES: usize =
    (THUMBNAIL_TILE_SIZE as usize) * (THUMBNAIL_TILE_SIZE as usize) * 4;

const THUMBNAIL_CONNECT_TIMEOUT: Duration = Duration::from_secs(3);
const THUMBNAIL_READ_TIMEOUT: Duration = Duration::from_secs(8);

/// Classified failure reason for catalog thumbnail validation, download, or decode (s-992).
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum ThumbnailFetchError {
    /// URI is malformed, non-`alch://`, or targets an authority outside the connected `assets_url`.
    RejectedUri(String),
    /// Sign-in bearer token is absent (fail-closed: never fetch before authentication).
    MissingAuth,
    /// Runtime [`crate::api::operator::AssetsOperatorGate`] blocked automatic Bearer send (s-1101).
    OperatorGateBlocked(String),
    /// HTTP transport or non-2xx response failure.
    Http(String),
    /// Payload exceeded [`THUMBNAIL_MAX_INPUT_BYTES`].
    InputTooLarge,
    /// Downloaded bytes did not match the `blake3` hash embedded in the `alch://` URI.
    Blake3Mismatch,
    /// Image header exceeded dimension/pixel limits.
    DimensionsExceeded { width: u32, height: u32 },
    /// Corrupt, truncated, or unsupported PNG payload.
    Decode(String),
}

impl std::fmt::Display for ThumbnailFetchError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::RejectedUri(msg) => write!(f, "thumbnail URI rejected: {msg}"),
            Self::MissingAuth => f.write_str("thumbnail fetch requires authenticated bearer token"),
            Self::OperatorGateBlocked(msg) => {
                write!(f, "thumbnail fetch blocked by operator gate: {msg}")
            }
            Self::Http(msg) => write!(f, "thumbnail HTTP failed: {msg}"),
            Self::InputTooLarge => write!(
                f,
                "thumbnail exceeds max input budget ({THUMBNAIL_MAX_INPUT_BYTES} bytes)"
            ),
            Self::Blake3Mismatch => f.write_str("thumbnail blake3 digest mismatch"),
            Self::DimensionsExceeded { width, height } => write!(
                f,
                "thumbnail dimensions {width}x{height} exceed limit ({THUMBNAIL_MAX_SOURCE_EDGE}px / {THUMBNAIL_MAX_SOURCE_PIXELS}px)"
            ),
            Self::Decode(msg) => write!(f, "thumbnail decode failed: {msg}"),
        }
    }
}

impl std::error::Error for ThumbnailFetchError {}

/// Fail-closed gate for a catalog row's `thumbnail_uri` against the connected `assets_url` (s-992).
///
/// Returns the normalized lowercase 64-char `blake3` hex digest on success.
pub(crate) fn validate_catalog_thumbnail_uri(
    uri: &str,
    connected_assets_url: &str,
) -> Result<String, ThumbnailFetchError> {
    let trimmed = uri.trim();
    if trimmed.is_empty() {
        return Err(ThumbnailFetchError::RejectedUri("empty URI".into()));
    }
    match alchemy_protocol::parse_asset_uri(trimmed) {
        Ok(alchemy_protocol::AssetUriRef::Blob {
            authority,
            blake3_hex,
        }) => {
            if !asset_uri_authority_allowed(authority, connected_assets_url) {
                return Err(ThumbnailFetchError::RejectedUri(format!(
                    "authority `{}` is not permitted for connected assets_url",
                    authority.unwrap_or_default()
                )));
            }
            Ok(blake3_hex.to_ascii_lowercase())
        }
        Ok(alchemy_protocol::AssetUriRef::Empty) => {
            Err(ThumbnailFetchError::RejectedUri("empty asset URI".into()))
        }
        Err(err) => Err(ThumbnailFetchError::RejectedUri(err.to_string())),
    }
}

/// Safely decode a bounded PNG payload into a fixed `64×64` RGBA8 tile (`16 KiB`).
///
/// Enforces byte-size, header dimension/pixel bounds *before* allocating the decode buffer,
/// checks decoded frame dimensions against the header, and center-crops into a square tile.
pub(crate) fn decode_thumbnail_png_rgba(bytes: &[u8]) -> Result<Vec<u8>, ThumbnailFetchError> {
    if bytes.is_empty() {
        return Err(ThumbnailFetchError::Decode("empty payload".into()));
    }
    if bytes.len() > THUMBNAIL_MAX_INPUT_BYTES {
        return Err(ThumbnailFetchError::InputTooLarge);
    }

    let mut decoder = png::Decoder::new_with_limits(
        Cursor::new(bytes),
        png::Limits {
            // Cap decompressed ancillary chunks (e.g. zTXt/iTXt/iCCP) + 1024x1024 RGBA decode budget.
            bytes: (THUMBNAIL_MAX_SOURCE_PIXELS as usize)
                .saturating_mul(4)
                .saturating_add(256 * 1024),
        },
    );
    decoder.set_transformations(
        png::Transformations::EXPAND | png::Transformations::STRIP_16 | png::Transformations::ALPHA,
    );
    let mut reader = decoder
        .read_info()
        .map_err(|e| ThumbnailFetchError::Decode(format!("read PNG info: {e}")))?;

    let header_w = reader.info().width;
    let header_h = reader.info().height;
    let pixels = u64::from(header_w).saturating_mul(u64::from(header_h));
    if header_w == 0
        || header_h == 0
        || header_w > THUMBNAIL_MAX_SOURCE_EDGE
        || header_h > THUMBNAIL_MAX_SOURCE_EDGE
        || pixels > THUMBNAIL_MAX_SOURCE_PIXELS
    {
        return Err(ThumbnailFetchError::DimensionsExceeded {
            width: header_w,
            height: header_h,
        });
    }

    let max_rgba_bytes = (THUMBNAIL_MAX_SOURCE_PIXELS as usize).saturating_mul(4);
    let out_size = reader.output_buffer_size();
    if out_size == 0 || out_size > max_rgba_bytes {
        return Err(ThumbnailFetchError::DimensionsExceeded {
            width: header_w,
            height: header_h,
        });
    }

    let mut buf = vec![0u8; out_size];
    let info = reader
        .next_frame(&mut buf)
        .map_err(|e| ThumbnailFetchError::Decode(format!("decode PNG frame: {e}")))?;
    if info.width != header_w || info.height != header_h {
        return Err(ThumbnailFetchError::Decode(format!(
            "decoded dimensions {}x{} mismatch header {}x{}",
            info.width, info.height, header_w, header_h
        )));
    }

    let frame = &buf[..info.buffer_size()];
    let rgba = frame_to_rgba8(frame, info.width, info.height, info.color_type)?;
    Ok(resample_center_crop_rgba(
        &rgba,
        info.width,
        info.height,
        THUMBNAIL_TILE_SIZE,
    ))
}

fn frame_to_rgba8(
    frame: &[u8],
    width: u32,
    height: u32,
    color_type: png::ColorType,
) -> Result<Vec<u8>, ThumbnailFetchError> {
    let pixel_count = (width as usize).saturating_mul(height as usize);
    match color_type {
        png::ColorType::Rgba => {
            if frame.len() < pixel_count.saturating_mul(4) {
                return Err(ThumbnailFetchError::Decode("truncated RGBA frame".into()));
            }
            Ok(frame[..pixel_count * 4].to_vec())
        }
        png::ColorType::Rgb => {
            if frame.len() < pixel_count.saturating_mul(3) {
                return Err(ThumbnailFetchError::Decode("truncated RGB frame".into()));
            }
            let mut out = Vec::with_capacity(pixel_count * 4);
            for &[r, g, b] in frame[..pixel_count * 3].as_chunks::<3>().0 {
                out.extend_from_slice(&[r, g, b, 255]);
            }
            Ok(out)
        }
        png::ColorType::GrayscaleAlpha => {
            if frame.len() < pixel_count.saturating_mul(2) {
                return Err(ThumbnailFetchError::Decode("truncated GA frame".into()));
            }
            let mut out = Vec::with_capacity(pixel_count * 4);
            for &[g, a] in frame[..pixel_count * 2].as_chunks::<2>().0 {
                out.extend_from_slice(&[g, g, g, a]);
            }
            Ok(out)
        }
        png::ColorType::Grayscale => {
            if frame.len() < pixel_count {
                return Err(ThumbnailFetchError::Decode("truncated Gray frame".into()));
            }
            let mut out = Vec::with_capacity(pixel_count * 4);
            for &g in &frame[..pixel_count] {
                out.extend_from_slice(&[g, g, g, 255]);
            }
            Ok(out)
        }
        other => Err(ThumbnailFetchError::Decode(format!(
            "unsupported PNG color type: {other:?}"
        ))),
    }
}

/// Center-crop + nearest/box resample into a square `dst_size × dst_size` RGBA8 tile.
fn resample_center_crop_rgba(src: &[u8], src_w: u32, src_h: u32, dst_size: u32) -> Vec<u8> {
    let side = src_w.min(src_h).max(1);
    let crop_x = (src_w.saturating_sub(side)) / 2;
    let crop_y = (src_h.saturating_sub(side)) / 2;
    let mut out = vec![0u8; (dst_size as usize) * (dst_size as usize) * 4];
    for dy in 0..dst_size {
        let sy = crop_y + ((u64::from(dy) * u64::from(side)) / u64::from(dst_size)) as u32;
        let sy = sy.min(src_h.saturating_sub(1));
        for dx in 0..dst_size {
            let sx = crop_x + ((u64::from(dx) * u64::from(side)) / u64::from(dst_size)) as u32;
            let sx = sx.min(src_w.saturating_sub(1));
            let si = ((sy * src_w + sx) * 4) as usize;
            let di = ((dy * dst_size + dx) * 4) as usize;
            if si + 4 <= src.len() && di + 4 <= out.len() {
                out[di..di + 4].copy_from_slice(&src[si..si + 4]);
            }
        }
    }
    out
}

fn thumbnail_http_agent() -> ureq::Agent {
    ureq::AgentBuilder::new()
        .timeout_connect(THUMBNAIL_CONNECT_TIMEOUT)
        .timeout_read(THUMBNAIL_READ_TIMEOUT)
        .redirects(5)
        .build()
}

/// Fetch, digest-verify, and decode one catalog thumbnail gated by [`crate::api::operator::AssetsOperatorGate`] (s-1101).
///
/// Fails closed with zero HTTP requests when the runtime Assets operator gate blocks Bearer sends.
pub(crate) fn fetch_catalog_thumbnail_rgba_checked(
    gate: &crate::api::operator::AssetsOperatorGate,
    connected_assets_url: &str,
    thumbnail_uri: &str,
    auth_token: &str,
) -> Result<Vec<u8>, ThumbnailFetchError> {
    if let Err(blocked) = gate.check_bearer_send(connected_assets_url) {
        return Err(ThumbnailFetchError::OperatorGateBlocked(
            blocked.to_string(),
        ));
    }
    fetch_catalog_thumbnail_rgba(connected_assets_url, thumbnail_uri, auth_token)
}

/// Fetch, digest-verify, and decode one catalog thumbnail from the connected `assets-server` (s-992).
///
/// Fails closed without performing any HTTP request when `thumbnail_uri` is not permitted or
/// `auth_token` is empty.
fn fetch_catalog_thumbnail_rgba(
    connected_assets_url: &str,
    thumbnail_uri: &str,
    auth_token: &str,
) -> Result<Vec<u8>, ThumbnailFetchError> {
    let blake3_hex = validate_catalog_thumbnail_uri(thumbnail_uri, connected_assets_url)?;
    if auth_token.trim().is_empty() {
        return Err(ThumbnailFetchError::MissingAuth);
    }

    let base = connected_assets_url.trim_end_matches('/');
    let url = format!("{base}/api/v1/blobs/{blake3_hex}");
    let authz = format!("Bearer {auth_token}");
    let resp = thumbnail_http_agent()
        .get(&url)
        .set("authorization", &authz)
        .call()
        .map_err(|e| ThumbnailFetchError::Http(e.to_string()))?;

    let mut limited = resp
        .into_reader()
        .take((THUMBNAIL_MAX_INPUT_BYTES as u64).saturating_add(1));
    let mut bytes = Vec::new();
    limited
        .read_to_end(&mut bytes)
        .map_err(|e| ThumbnailFetchError::Http(format!("read body: {e}")))?;
    if bytes.len() > THUMBNAIL_MAX_INPUT_BYTES {
        return Err(ThumbnailFetchError::InputTooLarge);
    }

    verify_blake3(&bytes, &blake3_hex).map_err(|_| ThumbnailFetchError::Blake3Mismatch)?;
    decode_thumbnail_png_rgba(&bytes)
}

#[cfg(test)]
mod tests {
    use super::*;

    const SAMPLE_HASH: &str = "fa24848fa7b971718ce6e8dc9bd2d211808fd64e4ddf555feb66d4f82ee1e72a";

    fn encode_test_png(width: u32, height: u32, rgba: &[u8]) -> Result<Vec<u8>, String> {
        let mut out = Vec::new();
        {
            let mut encoder = png::Encoder::new(&mut out, width, height);
            encoder.set_color(png::ColorType::Rgba);
            encoder.set_depth(png::BitDepth::Eight);
            let mut writer = encoder.write_header().map_err(|e| e.to_string())?;
            writer.write_image_data(rgba).map_err(|e| e.to_string())?;
        }
        Ok(out)
    }

    #[test]
    fn s992_validate_uri_allows_connected_assets_and_rejects_external_urls() {
        let rel = format!("alch:///blob/{SAMPLE_HASH}");
        assert_eq!(
            validate_catalog_thumbnail_uri(&rel, "https://assets.example.com"),
            Ok(SAMPLE_HASH.into())
        );

        let same_host = format!(
            "alch://ASSETS.EXAMPLE.COM/blob/{}",
            SAMPLE_HASH.to_uppercase()
        );
        assert_eq!(
            validate_catalog_thumbnail_uri(&same_host, "https://assets.example.com:8443"),
            Ok(SAMPLE_HASH.into())
        );

        // Arbitrary external HTTP(S) / data / file / foreign alch:// authorities must fail closed.
        let rejected = [
            "https://evil.example.org/thumb.png",
            "http://127.0.0.1:4002/api/v1/blobs/abc",
            "data:image/png;base64,iVBORw0KGgo=",
            "file:///C:/Windows/win.ini",
            &format!("alch://evil.example.org/blob/{SAMPLE_HASH}"),
            "",
        ];
        for uri in rejected {
            assert!(
                matches!(
                    validate_catalog_thumbnail_uri(uri, "https://assets.example.com"),
                    Err(ThumbnailFetchError::RejectedUri(_))
                ),
                "expected RejectedUri for {uri}"
            );
        }
    }

    #[test]
    fn s992_fetch_rejects_external_url_and_missing_auth_without_http() {
        let res = fetch_catalog_thumbnail_rgba(
            "https://assets.example.com",
            "https://evil.example.org/tracker.png",
            "secret-bearer",
        );
        assert!(matches!(res, Err(ThumbnailFetchError::RejectedUri(_))));

        let rel = format!("alch:///blob/{SAMPLE_HASH}");
        let res_no_auth = fetch_catalog_thumbnail_rgba("https://assets.example.com", &rel, "");
        assert_eq!(res_no_auth, Err(ThumbnailFetchError::MissingAuth));
    }

    #[test]
    fn s992_decode_enforces_input_bytes_dimensions_and_corrupt_data() -> Result<(), String> {
        // 1. Valid 4x2 PNG -> resampled into 64x64 RGBA8 tile (16 KiB).
        let mut px = Vec::with_capacity(4 * 2 * 4);
        for _ in 0..(4 * 2) {
            px.extend_from_slice(&[10, 120, 240, 255]);
        }
        let png_bytes = encode_test_png(4, 2, &px)?;
        let tile = decode_thumbnail_png_rgba(&png_bytes).map_err(|e| e.to_string())?;
        assert_eq!(tile.len(), THUMBNAIL_TILE_RGBA_BYTES);
        assert_eq!(&tile[0..4], &[10, 120, 240, 255]);

        // 2. Oversized byte payload rejected before decode.
        let huge = vec![0u8; THUMBNAIL_MAX_INPUT_BYTES + 1];
        assert_eq!(
            decode_thumbnail_png_rgba(&huge),
            Err(ThumbnailFetchError::InputTooLarge)
        );

        // 3. Corrupt / truncated bytes rejected cleanly.
        assert!(matches!(
            decode_thumbnail_png_rgba(b"not-a-png"),
            Err(ThumbnailFetchError::Decode(_))
        ));

        // 4. Header dimensions exceeding THUMBNAIL_MAX_SOURCE_EDGE rejected before pixel alloc.
        let wide_w = THUMBNAIL_MAX_SOURCE_EDGE + 1;
        let wide_row = vec![0u8; (wide_w as usize) * 4];
        let big_header = encode_test_png(wide_w, 1, &wide_row)?;
        assert_eq!(
            decode_thumbnail_png_rgba(&big_header),
            Err(ThumbnailFetchError::DimensionsExceeded {
                width: wide_w,
                height: 1,
            })
        );

        Ok(())
    }
}
