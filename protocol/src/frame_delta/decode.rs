use alchemy_protocol_fb::{
    frame_delta_buffer_has_identifier, root_as_frame_delta_with_opts, EntityPose, FrameDelta,
    VisualOverride,
};
use ed25519_dalek::VerifyingKey;

use crate::decode_limits::{
    DecodeLimitError, MAX_FRAME_BYTES, MAX_FRAME_REMOVES, MAX_FRAME_UPSERTS, MAX_VISUAL_OVERRIDES,
};
use crate::wire_crypto::{signature_from, verifying_key_from, WireCryptoError};
use crate::USER_ROOT_SLOTS_MAX;

use super::envelope::{
    frame_delta_verifier_options, FrameDeltaError, FRAME_DELTA_DOMAIN, FRAME_DELTA_HEADER_LEN,
    FRAME_DELTA_SIG_LEN,
};

/// Parse a 32-byte host Ed25519 public key once so receivers can cache [`VerifyingKey`] on the
/// 60Hz hot path without re-parsing every frame. Rejects small-order (weak) public keys.
pub fn parse_host_pub(host_pub: &[u8]) -> Result<VerifyingKey, WireCryptoError> {
    let vk = verifying_key_from(host_pub)?;
    if vk.is_weak() {
        return Err(WireCryptoError::BadPublicKey);
    }
    Ok(vk)
}

/// Verify outer envelope bounds, domain tag, and Ed25519 signature **before** running the
/// FlatBuffers Verifier. Returns the borrowed `fb_payload` slice on success.
pub fn verify_envelope_with_key<'a>(
    vk: &VerifyingKey,
    envelope: &'a [u8],
) -> Result<&'a [u8], FrameDeltaError> {
    if envelope.len() < FRAME_DELTA_HEADER_LEN {
        return Err(FrameDeltaError::EnvelopeTooShort {
            len: envelope.len(),
            min: FRAME_DELTA_HEADER_LEN,
        });
    }
    if envelope.len() > MAX_FRAME_BYTES {
        return Err(FrameDeltaError::PayloadTooLarge {
            len: envelope.len(),
            max: MAX_FRAME_BYTES,
        });
    }

    let domain_slice = &envelope[FRAME_DELTA_SIG_LEN..FRAME_DELTA_HEADER_LEN];
    if domain_slice != FRAME_DELTA_DOMAIN {
        let mut got = [0u8; 8];
        got.copy_from_slice(domain_slice);
        return Err(FrameDeltaError::InvalidDomainHeader(got));
    }

    let sig = signature_from(&envelope[..FRAME_DELTA_SIG_LEN])?;
    vk.verify_strict(&envelope[FRAME_DELTA_SIG_LEN..], &sig)
        .map_err(|_| FrameDeltaError::Crypto(WireCryptoError::VerifyFailed))?;

    Ok(&envelope[FRAME_DELTA_HEADER_LEN..])
}

/// Convenience wrapper around [`parse_host_pub`] + [`verify_envelope_with_key`].
pub fn verify_envelope<'a>(
    host_pub: &[u8],
    envelope: &'a [u8],
) -> Result<&'a [u8], FrameDeltaError> {
    let vk = parse_host_pub(host_pub)?;
    verify_envelope_with_key(&vk, envelope)
}

/// True when `pose`'s quaternion has finite, non-degenerate squared norm (`> 1e-24`).
pub fn entity_pose_quat_nonzero(pose: &EntityPose) -> bool {
    let rot = pose.rot();
    let n2 = rot.x() * rot.x() + rot.y() * rot.y() + rot.z() * rot.z() + rot.w() * rot.w();
    n2.is_finite() && n2 > 1e-24
}

/// True when all floating-point fields of `pose` are finite (position, rotation, scale, color).
pub fn entity_pose_is_finite(pose: &EntityPose) -> bool {
    let pos = pose.pos();
    let rot = pose.rot();
    let scale = pose.scale();
    let color = pose.color();
    pos.x().is_finite()
        && pos.y().is_finite()
        && pos.z().is_finite()
        && rot.x().is_finite()
        && rot.y().is_finite()
        && rot.z().is_finite()
        && rot.w().is_finite()
        && scale.x().is_finite()
        && scale.y().is_finite()
        && scale.z().is_finite()
        && color.r().is_finite()
        && color.g().is_finite()
        && color.b().is_finite()
        && color.a().is_finite()
}

/// True when all floating-point fields of `ov` are finite.
pub fn visual_override_is_finite(ov: &VisualOverride) -> bool {
    ov.v0().is_finite() && ov.v1().is_finite() && ov.v2().is_finite()
}

/// Post-Verifier structural, count, range, and numeric checks matching `decode_limits`.
pub fn check_frame_delta(delta: &FrameDelta<'_>) -> Result<(), FrameDeltaError> {
    let holder_max = USER_ROOT_SLOTS_MAX as u64;

    if let Some(upserts) = delta.upserts() {
        let count = upserts.len();
        if count > MAX_FRAME_UPSERTS {
            return Err(FrameDeltaError::Limit(DecodeLimitError::TooManyEntries {
                field: "upserts",
                count,
                max: MAX_FRAME_UPSERTS,
            }));
        }
        for (index, pose) in upserts.iter().enumerate() {
            let holder = u64::from(pose.holder());
            if holder > holder_max {
                return Err(FrameDeltaError::Limit(DecodeLimitError::ValueOutOfRange {
                    field: "entity.holder",
                    value: holder,
                    max: holder_max,
                }));
            }
            if !entity_pose_is_finite(pose) {
                return Err(FrameDeltaError::NonFiniteEntity { index });
            }
            if !entity_pose_quat_nonzero(pose) {
                return Err(FrameDeltaError::ZeroQuaternion { index });
            }
        }
    }

    if let Some(removes) = delta.removes() {
        let count = removes.len();
        if count > MAX_FRAME_REMOVES {
            return Err(FrameDeltaError::Limit(DecodeLimitError::TooManyEntries {
                field: "removes",
                count,
                max: MAX_FRAME_REMOVES,
            }));
        }
    }

    if let Some(acked) = delta.acked_intent_seq() {
        let count = acked.len();
        if count > USER_ROOT_SLOTS_MAX {
            return Err(FrameDeltaError::Limit(DecodeLimitError::TooManyEntries {
                field: "acked_intent_seq",
                count,
                max: USER_ROOT_SLOTS_MAX,
            }));
        }
    }

    if let Some(overrides) = delta.visual_overrides() {
        let count = overrides.len();
        if count > MAX_VISUAL_OVERRIDES {
            return Err(FrameDeltaError::Limit(DecodeLimitError::TooManyEntries {
                field: "visual_overrides",
                count,
                max: MAX_VISUAL_OVERRIDES,
            }));
        }
        for (index, ov) in overrides.iter().enumerate() {
            if !visual_override_is_finite(ov) {
                return Err(FrameDeltaError::NonFiniteVisualOverride { index });
            }
        }
    }

    Ok(())
}

/// Verify and decode a raw FlatBuffers `FrameDelta` payload (without outer signature envelope).
///
/// Checks `MAX_FRAME_BYTES`, performs an O(1) `"ALFD"` `file_identifier` pre-check on buffers of
/// at least 8 bytes (shorter buffers are rejected by the Verifier as `InvalidFlatbuffer`), runs
/// `root_as_frame_delta_with_opts` (explicit [`flatbuffers::VerifierOptions`]), and applies
/// [`check_frame_delta`]. Zero heap allocations on success.
pub fn decode_frame_delta_payload_checked<'a>(
    fb_payload: &'a [u8],
) -> Result<FrameDelta<'a>, FrameDeltaError> {
    if fb_payload.len() > MAX_FRAME_BYTES {
        return Err(FrameDeltaError::PayloadTooLarge {
            len: fb_payload.len(),
            max: MAX_FRAME_BYTES,
        });
    }
    if fb_payload.len() >= 8 && !frame_delta_buffer_has_identifier(fb_payload) {
        return Err(FrameDeltaError::MissingFileIdentifier);
    }
    let opts = frame_delta_verifier_options();
    let delta = root_as_frame_delta_with_opts(&opts, fb_payload)?;
    check_frame_delta(&delta)?;
    Ok(delta)
}

/// Full fail-closed receive path with a cached [`VerifyingKey`]:
/// bounds → domain header → Ed25519 signature → FlatBuffers Verifier + `"ALFD"` → `decode_limits`
/// + finite/quat checks. Zero heap allocations.
pub fn verify_and_decode_frame_delta_with_key<'a>(
    vk: &VerifyingKey,
    envelope: &'a [u8],
) -> Result<FrameDelta<'a>, FrameDeltaError> {
    let fb_payload = verify_envelope_with_key(vk, envelope)?;
    decode_frame_delta_payload_checked(fb_payload)
}

/// Full fail-closed receive path from raw 32-byte `host_pub` bytes.
pub fn verify_and_decode_frame_delta<'a>(
    host_pub: &[u8],
    envelope: &'a [u8],
) -> Result<FrameDelta<'a>, FrameDeltaError> {
    let fb_payload = verify_envelope(host_pub, envelope)?;
    decode_frame_delta_payload_checked(fb_payload)
}
