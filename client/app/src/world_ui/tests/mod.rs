//! Unit tests for `world_ui` split by guarantee boundary (`layout` solver vs `engine` dirty/LOD/hit vs `interactions` Wave 3 vs `arc` Wave 4).

mod arc;
mod engine;
mod grab_interaction;
mod interactions;
mod layout;
mod phase_b;

use alchemy_shared_sim::{ComponentKind, CrdtOp, OpTimestamp, PropValue, SceneStore};

use super::UiRectPx;

pub(super) fn ts(l: u64) -> OpTimestamp {
    OpTimestamp::new(l, 1)
}

pub(super) fn spawn(store: &mut SceneStore, id: u32, parent: Option<u32>, l: u64) {
    assert!(store
        .apply_sparse(CrdtOp::SpawnNode {
            ts: ts(l),
            node: id,
            parent,
        })
        .is_success());
}

pub(super) fn attach(store: &mut SceneStore, cid: u64, owner: u32, kind: ComponentKind, l: u64) {
    assert!(store
        .apply_sparse(CrdtOp::AttachComponent {
            ts: ts(l),
            component_id: cid,
            owner,
            kind,
        })
        .is_success());
}

pub(super) fn set_prop(store: &mut SceneStore, cid: u64, key: u32, val: PropValue, l: u64) {
    assert!(store
        .apply_sparse(CrdtOp::SetComponentProperty {
            ts: ts(l),
            component_id: cid,
            prop_key: key,
            value: val,
        })
        .is_success());
}

pub(super) fn assert_rect_approx(actual: UiRectPx, expected: UiRectPx) {
    assert!(
        (actual.x - expected.x).abs() < 1e-3
            && (actual.y - expected.y).abs() < 1e-3
            && (actual.w - expected.w).abs() < 1e-3
            && (actual.h - expected.h).abs() < 1e-3,
        "rect mismatch: actual={actual:?}, expected={expected:?}"
    );
}
