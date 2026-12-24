//! `Texture2D` `alch://` URI gate, bounded HTTP fetch, BLAKE3 verification,
//! and background `AssetDecodeBudget`-gated PNG → RGBA8 decoding (s-1102 / s-1116).
//!
//! Guarantees:
//! - Only `alch://[authority]/blob/<64-hex>` URIs targeting the connected `assets_url` host or
//!   an operator-approved external HTTPS authority (via [`resolve_asset_uri_target`]) ever perform
//!   HTTP requests; unlisted authorities, non-`alch://` schemes, and malformed URIs fail closed
//!   with zero network traffic.
//! - Connected-site fetches gate automatic Bearer sends with [`AssetsOperatorGate`]; external
//!   authority fetches are credential-free (no `Authorization` / `Cookie`) with `redirects(0)`.
//! - Downloaded payloads are read up to `MAX_INPUT_BYTES + 1`, digest-verified against the URI's
//!   `blake3` hex, and decoded into [`DecodedTextureRgba`] under [`AssetDecodeBudget`] on the
//!   background worker thread (never blocking the 90–120 Hz render thread).
//!
//! Non-guarantees:
//! - Cooperative mid-stream cancellation beyond `ureq` connect/read timeouts.
//! - BC7/KTX2 transcoding, mipmap generation, or disk caching.

use std::io::Read;

use crate::api::federation::AllowedAssetAuthority;
use crate::api::operator::AssetsOperatorGate;
use crate::asset_decode_budget::{AssetDecodeBudget, MAX_INPUT_BYTES};
use crate::material::{
    decode_texture2d_rgba, DecodedTextureRgba, TextureDecodeError, TEXTURE_CACHE_DEFAULT_MAX_EDGE,
};
use crate::mesh::verify_blake3;

use super::assets_http_agent;
use super::external::{
    fetch_external_blob_bytes, resolve_asset_uri_target, AssetUriTarget, ExternalFetchError,
};

/// Classified failure reason for `Texture2D` validation, download, verification, or decode (s-1102).
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum TextureFetchError {
    /// URI is malformed, empty, non-`alch://`, or targets an authority outside connected `assets_url`.
    RejectedUri(String),
    /// Sign-in bearer token is absent (fail-closed: never fetch before authentication).
    MissingAuth,
    /// Runtime [`AssetsOperatorGate`] blocked automatic Bearer send (s-1101).
    OperatorGateBlocked(String),
    /// HTTP transport or non-2xx response failure.
    Http(String),
    /// Payload exceeded [`MAX_INPUT_BYTES`].
    InputTooLarge { actual: usize, max: usize },
    /// Downloaded bytes did not match the `blake3` hash embedded in the `alch://` URI.
    Blake3Mismatch,
    /// PNG decode or [`AssetDecodeBudget`] failure.
    Decode(TextureDecodeError),
}

impl std::fmt::Display for TextureFetchError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::RejectedUri(msg) => write!(f, "Texture2D URI rejected: {msg}"),
            Self::MissingAuth => f.write_str("Texture2D fetch requires authenticated bearer token"),
            Self::OperatorGateBlocked(msg) => {
                write!(f, "Texture2D fetch blocked by operator gate: {msg}")
            }
            Self::Http(msg) => write!(f, "Texture2D HTTP failed: {msg}"),
            Self::InputTooLarge { actual, max } => {
                write!(
                    f,
                    "Texture2D input {actual} bytes exceeds budget {max} bytes"
                )
            }
            Self::Blake3Mismatch => f.write_str("Texture2D blake3 digest mismatch"),
            Self::Decode(err) => write!(f, "Texture2D decode failed: {err}"),
        }
    }
}

impl std::error::Error for TextureFetchError {}

/// Verify `expected_blake3_hex` and decode PNG bytes into RGBA8 under `budget` (s-1102).
pub(crate) fn verify_and_decode_texture2d_bytes(
    bytes: &[u8],
    expected_blake3_hex: &str,
    max_edge: u32,
    budget: &mut AssetDecodeBudget,
) -> Result<DecodedTextureRgba, TextureFetchError> {
    if bytes.len() > budget.max_input_bytes {
        return Err(TextureFetchError::InputTooLarge {
            actual: bytes.len(),
            max: budget.max_input_bytes,
        });
    }
    verify_blake3(bytes, expected_blake3_hex).map_err(|_| TextureFetchError::Blake3Mismatch)?;
    decode_texture2d_rgba(bytes, max_edge, budget).map_err(TextureFetchError::Decode)
}

/// Fetch, BLAKE3-verify, and decode one `Texture2D` asset from the connected `assets-server` (s-1102).
///
/// Fails closed with zero HTTP traffic on invalid/external-authority URIs, blocked operator gate,
/// or missing bearer token.
#[cfg(test)]
pub(crate) fn fetch_texture2d_rgba_checked(
    gate: &AssetsOperatorGate,
    connected_assets_url: &str,
    uri: &str,
    auth_token: &str,
    place_read: Option<&str>,
) -> Result<DecodedTextureRgba, TextureFetchError> {
    fetch_texture2d_rgba_checked_with_allowlist(
        gate,
        connected_assets_url,
        &[],
        uri,
        auth_token,
        place_read,
    )
}

/// Fetch, BLAKE3-verify, and decode one `Texture2D` asset from either connected `assets-server`
/// (authenticated) or an operator-approved external authority (credential-free, `redirects(0)`,
/// `blake3` verified, `AssetDecodeBudget` enforced; s-1116).
pub(crate) fn fetch_texture2d_rgba_checked_with_allowlist(
    gate: &AssetsOperatorGate,
    connected_assets_url: &str,
    allowed_external: &[AllowedAssetAuthority],
    uri: &str,
    auth_token: &str,
    place_read: Option<&str>,
) -> Result<DecodedTextureRgba, TextureFetchError> {
    match resolve_asset_uri_target(uri, connected_assets_url, allowed_external)
        .map_err(TextureFetchError::RejectedUri)?
    {
        AssetUriTarget::ConnectedAssets { blake3_hex } => {
            if let Err(blocked) = gate.check_bearer_send(connected_assets_url) {
                return Err(TextureFetchError::OperatorGateBlocked(blocked.to_string()));
            }
            if auth_token.trim().is_empty() {
                return Err(TextureFetchError::MissingAuth);
            }

            let base = connected_assets_url.trim_end_matches('/');
            let url = format!("{base}/api/v1/blobs/{blake3_hex}");
            let authz = format!("Bearer {auth_token}");
            let mut req = assets_http_agent().get(&url).set("authorization", &authz);
            if let Some(token) = place_read.filter(|t| !t.is_empty()) {
                req = req.set("x-alchemy-place-read", token);
            }
            let resp = req
                .call()
                .map_err(|e| TextureFetchError::Http(e.to_string()))?;

            let mut limited = resp
                .into_reader()
                .take((MAX_INPUT_BYTES as u64).saturating_add(1));
            let mut bytes = Vec::new();
            limited
                .read_to_end(&mut bytes)
                .map_err(|e| TextureFetchError::Http(format!("read body: {e}")))?;

            let mut budget = AssetDecodeBudget::standard();
            verify_and_decode_texture2d_bytes(
                &bytes,
                &blake3_hex,
                TEXTURE_CACHE_DEFAULT_MAX_EDGE,
                &mut budget,
            )
        }
        AssetUriTarget::ExternalAllowed {
            base_url,
            blake3_hex,
            ..
        } => {
            // Credential-free external fetch (no User Bearer Authorization, redirects(0));
            // input-size cap and blake3 verification are already enforced inside.
            let bytes = fetch_external_blob_bytes(&base_url, &blake3_hex, place_read).map_err(
                |e| match e {
                    ExternalFetchError::Http(msg) => TextureFetchError::Http(msg),
                    ExternalFetchError::InputTooLarge { actual, max } => {
                        TextureFetchError::InputTooLarge { actual, max }
                    }
                    ExternalFetchError::Blake3Mismatch => TextureFetchError::Blake3Mismatch,
                },
            )?;
            let mut budget = AssetDecodeBudget::standard();
            decode_texture2d_rgba(&bytes, TEXTURE_CACHE_DEFAULT_MAX_EDGE, &mut budget)
                .map_err(TextureFetchError::Decode)
        }
    }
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
    fn s1102_external_authority_texture2d_uri_fails_closed_without_http() {
        let gate = AssetsOperatorGate::new();
        let foreign_uri = format!("alch://evil.example.org/blob/{SAMPLE_HASH}");
        let res = fetch_texture2d_rgba_checked(
            &gate,
            "https://assets.example.com",
            &foreign_uri,
            "secret-bearer",
            None,
        );
        assert!(
            matches!(res, Err(TextureFetchError::RejectedUri(_))),
            "unknown external authority must fail closed without HTTP, got {res:?}"
        );

        // Even with a non-empty allowlist, unlisted authorities still fail closed without HTTP.
        let allowlist = vec![AllowedAssetAuthority {
            authority: "assets.mori.example".into(),
            scheme: "https".into(),
            operator_id: None,
        }];
        let res_with_list = fetch_texture2d_rgba_checked_with_allowlist(
            &gate,
            "https://assets.example.com",
            &allowlist,
            &foreign_uri,
            "secret-bearer",
            None,
        );
        assert!(
            matches!(res_with_list, Err(TextureFetchError::RejectedUri(_))),
            "unlisted authority with non-empty allowlist must fail closed, got {res_with_list:?}"
        );
    }

    #[test]
    fn s1102_verify_and_decode_rejects_blake3_mismatch_budget_exceeded_and_corrupt_png(
    ) -> Result<(), String> {
        let png_bytes = encode_test_png(2, 2, &[255u8; 16])?;
        let actual_hex = crate::mesh::blake3_hex(&png_bytes);

        // 1) Valid PNG + matching blake3 decodes cleanly.
        let mut ok_budget = AssetDecodeBudget::standard();
        let decoded = verify_and_decode_texture2d_bytes(
            &png_bytes,
            &actual_hex,
            TEXTURE_CACHE_DEFAULT_MAX_EDGE,
            &mut ok_budget,
        )
        .map_err(|e| e.to_string())?;
        assert_eq!((decoded.width, decoded.height), (2, 2));
        assert_eq!(decoded.rgba.len(), 16);

        // 2) BLAKE3 mismatch fails closed before decode.
        let mut mismatch_budget = AssetDecodeBudget::standard();
        assert_eq!(
            verify_and_decode_texture2d_bytes(
                &png_bytes,
                SAMPLE_HASH,
                TEXTURE_CACHE_DEFAULT_MAX_EDGE,
                &mut mismatch_budget,
            ),
            Err(TextureFetchError::Blake3Mismatch)
        );

        // 3) AssetDecodeBudget pixel cap exceeded fails closed.
        let mut tight_budget = AssetDecodeBudget::standard();
        tight_budget.max_image_pixels = 2;
        assert!(matches!(
            verify_and_decode_texture2d_bytes(
                &png_bytes,
                &actual_hex,
                TEXTURE_CACHE_DEFAULT_MAX_EDGE,
                &mut tight_budget,
            ),
            Err(TextureFetchError::Decode(
                TextureDecodeError::PixelBudgetExceeded { .. }
            ))
        ));

        // 4) Corrupt PNG bytes (even with matching blake3) fail closed.
        let corrupt = b"not-a-valid-png-payload";
        let corrupt_hex = crate::mesh::blake3_hex(corrupt);
        let mut corrupt_budget = AssetDecodeBudget::standard();
        assert!(matches!(
            verify_and_decode_texture2d_bytes(
                corrupt,
                &corrupt_hex,
                TEXTURE_CACHE_DEFAULT_MAX_EDGE,
                &mut corrupt_budget,
            ),
            Err(TextureFetchError::Decode(TextureDecodeError::DecodeFailed(
                _
            )))
        ));

        Ok(())
    }
}
