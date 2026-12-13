//! x0164: opaque frame/snapshot payload → canvas preview contract (no WebGPU).
//!
//! # Guarantees
//! - Treats inbound NarrowJoin payloads as **opaque bytes** (demo ASCII or future sealed blobs).
//! - Produces a short UTF-8 lossy label + stable RGB fill for 2D canvas bands.
//! - Does **not** decode protobuf `RenderFrame` or open Room AEAD.
//!
//! # Non-guarantees
//! - Browser canvas / `web-sys` bindings (shell.js paints from the same contract).
//! - Production sealed Host frames looking correct.

/// Max chars kept in the preview label (rest replaced with `…`).
pub const PREVIEW_LABEL_MAX_CHARS: usize = 48;

/// Canvas-oriented preview of one opaque space-frame payload.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OpaquePreview {
    /// Lossy UTF-8 label truncated to [`PREVIEW_LABEL_MAX_CHARS`].
    pub label: String,
    /// Deterministic fill color from payload bytes (sRGB 0..=255).
    pub fill_rgb: [u8; 3],
}

/// Build a preview for an opaque WT / RoomBus payload (frame_delta or snapshot body).
pub fn opaque_payload_preview(payload: &[u8]) -> OpaquePreview {
    OpaquePreview {
        label: lossy_label(payload),
        fill_rgb: payload_rgb(payload),
    }
}

fn lossy_label(payload: &[u8]) -> String {
    if payload.is_empty() {
        return "(empty)".into();
    }
    let raw = String::from_utf8_lossy(payload);
    let printable: String = raw
        .chars()
        .map(|c| {
            if c.is_control() && c != '\n' && c != '\t' {
                '�'
            } else {
                c
            }
        })
        .collect();
    let mut out = String::new();
    for (i, ch) in printable.chars().enumerate() {
        if i >= PREVIEW_LABEL_MAX_CHARS {
            out.push('…');
            break;
        }
        out.push(ch);
    }
    out
}

/// FNV-1a 32-bit → RGB (avoid near-black so bands stay visible on dark UI).
fn payload_rgb(payload: &[u8]) -> [u8; 3] {
    let mut h: u32 = 0x811c_9dc5;
    for b in payload {
        h ^= u32::from(*b);
        h = h.wrapping_mul(0x0100_0193);
    }
    let r = 64 + ((h & 0xff) as u8 / 2);
    let g = 64 + (((h >> 8) & 0xff) as u8 / 2);
    let b = 64 + (((h >> 16) & 0xff) as u8 / 2);
    [r, g, b]
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn demo_seeds_have_stable_labels_and_rgb() {
        let frame = opaque_payload_preview(b"demo-frame-1");
        assert_eq!(frame.label, "demo-frame-1");
        // Locked so shell.js FNV mirror stays in sync (x0164).
        assert_eq!(frame.fill_rgb, [106, 178, 166]);
        let snap = opaque_payload_preview(b"demo-snap-1");
        assert_eq!(snap.label, "demo-snap-1");
        assert_eq!(snap.fill_rgb, [103, 134, 90]);
    }

    #[test]
    fn del_and_c1_controls_become_replacement() {
        // DEL + UTF-8 encoded U+0085 (C1 NEL) → two replacement chars.
        let p = opaque_payload_preview(&[0x7f, 0xc2, 0x85]);
        assert_eq!(p.label, "��");
    }

    #[test]
    fn empty_and_binary_are_safe() {
        assert_eq!(opaque_payload_preview(b"").label, "(empty)");
        let bin = opaque_payload_preview(&[0x00, 0xff, 0x80]);
        assert!(!bin.label.is_empty());
        assert!(bin.fill_rgb.iter().all(|&c| c >= 64));
    }

    #[test]
    fn truncates_long_labels() {
        let long = vec![b'a'; PREVIEW_LABEL_MAX_CHARS + 10];
        let p = opaque_payload_preview(&long);
        assert!(p.label.ends_with('…'));
        assert!(p.label.chars().count() <= PREVIEW_LABEL_MAX_CHARS + 1);
    }
}
