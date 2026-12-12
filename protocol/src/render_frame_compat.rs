//! Shared `RenderFrame` pin / signature compat test vector (P0-1 / W1).
//!
//! Not a wire API. Fixed seed + frames exist so golden hex and CI stay lockstep.
//! Regenerate: `cargo run --example gen_render_frame_compat` (cwd `protocol/`).
//!
//! # Guarantees
//! - Deterministic Ed25519 seed → stable `host_pub` / signed frame bytes.
//! - `pre_s24_frame` encodes **without** protobuf field 11 (`visual_overrides`).
//!
//! # Non-guarantees
//! - Bytes frozen from a historical git commit blob; regen rebuilds from this module.

use crate::wire_crypto::SigningKey;
use crate::{Entity, RenderFrame, VolatileVisualOverride};

/// Ed25519 seed (`0x52` × 32) for the compat vector.
pub const SEED: [u8; 32] = [0x52; 32];

/// Signing key for the vector.
pub fn key() -> SigningKey {
    SigningKey::from_bytes(&SEED)
}

/// Pre-s24 wire **shape**: same fields as before `visual_overrides`, empty overrides list
/// (proto3 omits field 11 tags when empty).
pub fn pre_s24_frame() -> RenderFrame {
    RenderFrame {
        tick: 42,
        host_time_ms: 1_700_000_000_000,
        upserts: vec![Entity {
            id: 7,
            x: 1.5,
            y: 2.25,
            z: -0.5,
            r: 1.0,
            g: 0.5,
            b: 0.25,
            a: 1.0,
            qx: 0.0,
            qy: 0.0,
            qz: 0.0,
            qw: 1.0,
            sx: 1.0,
            sy: 1.0,
            sz: 1.0,
            holder: 0,
        }],
        removes: vec![3],
        host_sig: vec![],
        sim_tick: 84,
        redundancy: 1,
        acked_intent_seq: vec![9],
        scene_rev: 11,
        scene_snapshot: None,
        visual_overrides: vec![],
    }
}

/// Current-schema frame with non-empty `visual_overrides` (field 11 present on the wire).
pub fn s24_frame_with_overrides() -> RenderFrame {
    let mut frame = pre_s24_frame();
    frame.visual_overrides = vec![
        VolatileVisualOverride {
            component_id: 1001,
            kind: 1, // LightIntensity
            v0: 2.5,
            v1: 0.0,
            v2: 0.0,
        },
        VolatileVisualOverride {
            component_id: 1002,
            kind: 2, // MaterialEmissive
            v0: 0.1,
            v1: 0.2,
            v2: 0.3,
        },
    ];
    frame
}

/// True when `payload` contains a protobuf tag for field 11 (length-delimited).
///
/// Reads protobuf keys as full varints so field numbers ≥ 16 do not desync the scan.
/// Value varints (wire type 0) are skipped as opaque up to 10 bytes so `uint64` fields
/// such as `host_time_ms` do not fail a u32 decode.
pub fn contains_field11_tag(payload: &[u8]) -> bool {
    // RenderFrame.visual_overrides = 11; wire type 2 → key = (11 << 3) | 2 = 0x5a.
    const FIELD11: u64 = 11;
    let mut i = 0;
    while i < payload.len() {
        let Some((key, next)) = read_varint_u64(payload, i) else {
            return false;
        };
        i = next;
        let field = key >> 3;
        let wire_type = key & 0x07;
        match wire_type {
            0 => {
                let Some(next) = skip_varint(payload, i) else {
                    return false;
                };
                i = next;
            }
            1 => {
                i = i.saturating_add(8);
                if i > payload.len() {
                    return false;
                }
            }
            2 => {
                let Some((len, next)) = read_varint_u64(payload, i) else {
                    return false;
                };
                i = next;
                if field == FIELD11 {
                    return true;
                }
                i = i.saturating_add(len as usize);
                if i > payload.len() {
                    return false;
                }
            }
            5 => {
                i = i.saturating_add(4);
                if i > payload.len() {
                    return false;
                }
            }
            _ => return false,
        }
    }
    false
}

fn read_varint_u64(buf: &[u8], mut i: usize) -> Option<(u64, usize)> {
    let mut value = 0u64;
    let mut shift = 0u32;
    loop {
        if i >= buf.len() || shift > 63 {
            return None;
        }
        let b = buf[i];
        i += 1;
        value |= u64::from(b & 0x7f) << shift;
        if b & 0x80 == 0 {
            return Some((value, i));
        }
        shift += 7;
    }
}

fn skip_varint(buf: &[u8], mut i: usize) -> Option<usize> {
    let start = i;
    loop {
        if i >= buf.len() || i - start > 10 {
            return None;
        }
        let b = buf[i];
        i += 1;
        if b & 0x80 == 0 {
            return Some(i);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use prost::Message;

    #[test]
    fn pre_s24_encode_omits_field11_tag() {
        let bytes = pre_s24_frame().encode_to_vec();
        assert!(
            !contains_field11_tag(&bytes),
            "empty visual_overrides must omit field 11 on the wire"
        );
    }

    #[test]
    fn s24_encode_includes_field11_tag() {
        let bytes = s24_frame_with_overrides().encode_to_vec();
        assert!(contains_field11_tag(&bytes));
    }
}
