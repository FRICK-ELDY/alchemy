use alchemy_protocol::edit_op::Op;

use super::*;

#[test]
fn bind_clears_only_after_note_put_ok() {
    let mut s = IntentSession::new();
    assert!(s.bind_pending());
    let ev = s.signed_intent(Some("jwt"), IntentBody::default());
    assert!(!ev.room_token.is_empty());
    assert!(s.bind_pending());
    s.note_bind_put_ok();
    assert!(s.bind_pending());
    s.note_bind_put_ok();
    s.note_bind_put_ok();
    assert!(!s.bind_pending());
    let steady = s.signed_intent(Some("jwt"), IntentBody::default());
    assert!(steady.room_token.is_empty());
}

/// Regression: positional `expected`/`new` swap → host STALE and orphan Empty (s-717).
#[test]
fn sign_edit_reparent_maps_named_expected_and_new_parent() {
    let spec = EditReparentSpec {
        child_entity_id: 42,
        expected_parent_entity_id: 0,
        new_parent_entity_id: 99,
    };
    assert_eq!(
        spec.into_wire(),
        alchemy_protocol::EditReparent {
            child_entity_id: 42,
            expected_parent_entity_id: 0,
            new_parent_entity_id: 99,
        }
    );
    let mut s = IntentSession::new();
    let proposal = s.sign_edit_reparent("room", 7, spec);
    let Some(Op::Reparent(r)) = proposal.ops.first().and_then(|o| o.op.as_ref()) else {
        panic!("expected Reparent op");
    };
    assert_eq!(r.child_entity_id, 42);
    assert_eq!(r.expected_parent_entity_id, 0);
    assert_eq!(r.new_parent_entity_id, 99);
}
