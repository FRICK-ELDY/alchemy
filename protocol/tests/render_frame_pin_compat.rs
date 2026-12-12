//! P0-1 / W1: `RenderFrame.visual_overrides` signing-domain pin gate.
//!
//! Guarantees:
//! - [`PROTOCOL_PIN`] differs from [`PREVIOUS_PROTOCOL_PIN`] so
//!   [`protocol_pin_matches`] (Manifest/Presence entry predicate) rejects the old pin.
//! - Golden pre-s24 wire shape (no field 11) verifies under the current schema.
//! - Golden frames with non-empty `visual_overrides` verify; stripping field 11
//!   (old-peer re-encode) breaks verification — signatures are never loosened.
//!
//! Non-guarantees: live join UX copy; automatic upgrade paths between pins;
//! golden bytes frozen from a historical git commit (regen rebuilds from
//! [`alchemy_protocol::render_frame_compat`]).

use alchemy_protocol::render_frame_compat::{self as tv};
use alchemy_protocol::wire_crypto::{
    frame_signing_bytes, public_key_bytes, sign_frame, verify_frame,
};
use alchemy_protocol::{protocol_pin_matches, RenderFrame, PREVIOUS_PROTOCOL_PIN, PROTOCOL_PIN};
use prost::Message;

fn read_hex(name: &str) -> Vec<u8> {
    let path = format!(
        "{}/testdata/render_frame_compat/{}",
        env!("CARGO_MANIFEST_DIR"),
        name
    );
    let text = std::fs::read_to_string(&path).unwrap_or_else(|e| panic!("read {path}: {e}"));
    hex::decode(text.trim()).unwrap_or_else(|e| panic!("hex {path}: {e}"))
}

#[test]
fn pin_bumped_and_previous_rejected_by_entry_predicate() {
    assert_eq!(PROTOCOL_PIN, "alchemy-protocol/0.29.0-s24");
    assert_eq!(PREVIOUS_PROTOCOL_PIN, "alchemy-protocol/0.28.0-s562");
    assert_ne!(PROTOCOL_PIN, PREVIOUS_PROTOCOL_PIN);
    assert!(protocol_pin_matches(PROTOCOL_PIN));
    // Same predicate as alchemy_client_trust::gate_manifest_identity / gate_presence_pin.
    assert!(
        !protocol_pin_matches(PREVIOUS_PROTOCOL_PIN),
        "pre-bump pin must fail closed at Manifest/Presence entry"
    );
}

#[test]
fn golden_pre_s24_frame_verifies_under_current_schema() {
    let host_pub = read_hex("host_pub.hex");
    let bytes = read_hex("pre_s24_frame.pb.hex");
    assert!(
        !tv::contains_field11_tag(&bytes),
        "pre-s24 golden must omit field 11 on the wire"
    );
    let frame = RenderFrame::decode(bytes.as_slice()).expect("decode pre_s24 golden");
    assert!(frame.visual_overrides.is_empty());
    assert_eq!(public_key_bytes(&tv::key()), host_pub);
    verify_frame(&host_pub, &frame).expect("pre-s24 golden must verify on current schema");
}

#[test]
fn golden_s24_frame_with_overrides_verifies_under_current_schema() {
    let host_pub = read_hex("host_pub.hex");
    let bytes = read_hex("s24_frame_with_overrides.pb.hex");
    assert!(tv::contains_field11_tag(&bytes));
    let frame = RenderFrame::decode(bytes.as_slice()).expect("decode s24 golden");
    assert_eq!(frame.visual_overrides.len(), 2);
    verify_frame(&host_pub, &frame).expect("s24 golden must verify on current schema");
}

#[test]
fn non_empty_visual_overrides_change_signing_bytes_when_stripped() {
    // Models an old peer that drops unknown field 11 before re-encoding for verify.
    let key = tv::key();
    let mut with_overrides = tv::s24_frame_with_overrides();
    sign_frame(&key, &mut with_overrides);
    let host_pub = public_key_bytes(&key);
    assert!(verify_frame(&host_pub, &with_overrides).is_ok());

    let signed = frame_signing_bytes(&with_overrides);
    let mut stripped = with_overrides.clone();
    stripped.visual_overrides.clear();
    let stripped_bytes = frame_signing_bytes(&stripped);
    assert_ne!(
        signed, stripped_bytes,
        "non-empty visual_overrides must alter signing bytes"
    );
    assert!(
        verify_frame(&host_pub, &stripped).is_err(),
        "stripped re-encode must not verify — signatures stay strict"
    );
}

#[test]
fn golden_vectors_match_deterministic_regen() {
    let key = tv::key();
    let host_pub = public_key_bytes(&key);
    assert_eq!(read_hex("host_pub.hex"), host_pub);

    let mut pre = tv::pre_s24_frame();
    sign_frame(&key, &mut pre);
    assert_eq!(read_hex("pre_s24_frame.pb.hex"), pre.encode_to_vec());

    let mut with = tv::s24_frame_with_overrides();
    sign_frame(&key, &mut with);
    assert_eq!(
        read_hex("s24_frame_with_overrides.pb.hex"),
        with.encode_to_vec()
    );
}
