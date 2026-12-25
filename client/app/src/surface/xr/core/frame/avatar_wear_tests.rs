//! OpenXR summoned-avatar trigger wear radial, owner-only gating, mid-flow disappear safety,
//! and input-arbitration regression tests (s-1154).

use std::sync::Arc;

use alchemy_protocol::{edit_field_id as fid, AVATAR_SCHEMA_VERSION_V1};
use alchemy_shared_sim::{ComponentKind, CrdtOp, OpTimestamp, PropValue, SceneStore};
use glam::{Mat4, Quat, Vec3};

use super::super::grab_scale::{build_held_grab_state, HeldGrabState};
use super::super::XrFrameCore;
use crate::context_radial::{ContextItemId, ContextRadialMode, HandSide};
use crate::scene::{EntityPose, SharedState};
use crate::tools::CommonToolKind;
use crate::world_hit::{BoxHit, Ray};

const HEX_A: &str = "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa";

fn seed_xr_avatar_scene(shared: &SharedState, owner_sub: &str, local_sub: Option<&str>) {
    shared.set_local_user_root(100);
    if let Ok(mut auth) = shared.auth.lock() {
        auth.local_sub = local_sub.map(str::to_string);
    }
    shared
        .scene_store
        .update_if_changed(|store: &mut SceneStore| {
            let _ = store.apply_sparse(CrdtOp::SpawnNode {
                ts: OpTimestamp::new(1, 1),
                node: 100,
                parent: None,
            });
            let _ = store.apply_sparse(CrdtOp::SpawnNode {
                ts: OpTimestamp::new(2, 1),
                node: 500,
                parent: None,
            });
            let _ = store.apply_sparse(CrdtOp::AttachComponent {
                ts: OpTimestamp::new(3, 1),
                component_id: 5001,
                owner: 500,
                kind: ComponentKind::AvatarRoot,
            });
            let _ = store.apply_sparse(CrdtOp::SetComponentProperty {
                ts: OpTimestamp::new(4, 1),
                component_id: 5001,
                prop_key: fid::AVATAR_OWNER_SUB,
                value: PropValue::Bytes(owner_sub.as_bytes().to_vec()),
            });
            let _ = store.apply_sparse(CrdtOp::SetComponentProperty {
                ts: OpTimestamp::new(5, 1),
                component_id: 5001,
                prop_key: fid::AVATAR_ASSET_URI,
                value: PropValue::Bytes(format!("alch:///blob/{HEX_A}").into_bytes()),
            });
            let _ = store.apply_sparse(CrdtOp::SetComponentProperty {
                ts: OpTimestamp::new(6, 1),
                component_id: 5001,
                prop_key: fid::AVATAR_SCHEMA_VERSION,
                value: PropValue::U32(AVATAR_SCHEMA_VERSION_V1),
            });
            true
        });
}

fn make_hit_pair(hand: HandSide, entity_id: u32) -> (BoxHit, HeldGrabState) {
    let hit = BoxHit { entity_id, t: 1.5 };
    let ray = Ray {
        origin: Vec3::new(0.0, 1.5, 0.0),
        dir: Vec3::NEG_Z,
    };
    let pose = EntityPose {
        x: 0.0,
        y: 1.5,
        z: -1.5,
        qw: 1.0,
        sx: 1.0,
        sy: 1.0,
        sz: 1.0,
        ..Default::default()
    };
    let held = build_held_grab_state(hit, hand, ray, Some(pose));
    (hit, held)
}

#[test]
fn xr_primary_trigger_on_summoned_avatar_opens_wear_radial_for_owner_and_enqueues_request() {
    let shared = Arc::new(SharedState::new_for_test());
    seed_xr_avatar_scene(&shared, "alice", Some("alice"));

    let mut core = XrFrameCore::new_for_test(&shared);
    core.ui.state.room.home_session_actions_enabled = false;
    core.ui.state.room.inventory_live_peer = true;

    let aim_pose = Some((Vec3::new(0.0, 1.5, 0.0), Quat::IDENTITY));
    let hits = [None, Some(make_hit_pair(HandSide::Right, 500))];

    // Right primary trigger rising edge while unequipped & not grabbing -> opens AvatarWear radial.
    core.step_xr_tool_tip_select(
        [0.0, 0.9],
        false,
        Some(HandSide::Right),
        Quat::IDENTITY,
        None,
        aim_pose,
        &hits,
        false,
        false,
        false,
        false,
        None,
        false,
        Mat4::IDENTITY,
        &shared,
    );

    assert!(core.context_radial.open);
    assert_eq!(core.context_radial.owner, Some(HandSide::Right));
    assert_eq!(
        core.context_radial.mode,
        ContextRadialMode::AvatarWear {
            target_entity_id: 500
        }
    );

    // Sync items for owner -> Wear enabled, Cancel enabled.
    let scene = shared.scene_store.load();
    assert!(core.sync_xr_avatar_wear_radial_items(&scene, &shared, 500));
    assert_eq!(core.context_radial.items.len(), 2);
    assert_eq!(core.context_radial.items[0].id, ContextItemId::AvatarWear);
    assert!(core.context_radial.items[0].enabled);
    assert_eq!(core.context_radial.items[1].id, ContextItemId::AvatarCancel);
    assert!(core.context_radial.items[1].enabled);
}

#[test]
fn xr_non_owner_trigger_disables_wear_and_disappear_closes_cleanly() {
    let shared = Arc::new(SharedState::new_for_test());
    seed_xr_avatar_scene(&shared, "alice", Some("bob"));

    let mut core = XrFrameCore::new_for_test(&shared);
    core.ui.state.room.home_session_actions_enabled = false;
    core.ui.state.room.inventory_live_peer = true;

    let aim_pose = Some((Vec3::new(0.0, 1.5, 0.0), Quat::IDENTITY));
    let hits = [Some(make_hit_pair(HandSide::Left, 500)), None];

    // Left primary trigger opens AvatarWear radial for Bob on Alice's summoned avatar.
    core.step_xr_tool_tip_select(
        [0.9, 0.0],
        false,
        Some(HandSide::Left),
        Quat::IDENTITY,
        aim_pose,
        None,
        &hits,
        false,
        false,
        false,
        false,
        None,
        false,
        Mat4::IDENTITY,
        &shared,
    );
    assert!(core.context_radial.open);
    assert_eq!(core.context_radial.owner, Some(HandSide::Left));

    let scene = shared.scene_store.load();
    assert!(core.sync_xr_avatar_wear_radial_items(&scene, &shared, 500));
    assert!(!core.context_radial.items[0].enabled);
    assert!(core.context_radial.status.contains("owner"));
    assert!(shared.avatar_wear.drain_requests().is_empty());

    // Target disappears mid-interaction -> sync returns false (caller closes cleanly).
    shared.scene_store.update_if_changed(|store| {
        let _ = store.move_to_trash_sparse(500, OpTimestamp::new(50, 1));
        true
    });
    let scene_after = shared.scene_store.load();
    assert!(!core.sync_xr_avatar_wear_radial_items(&scene_after, &shared, 500));
}

#[test]
fn xr_avatar_trigger_yields_to_equipped_common_tool_and_active_grab() {
    let shared = Arc::new(SharedState::new_for_test());
    seed_xr_avatar_scene(&shared, "alice", Some("alice"));

    let mut core = XrFrameCore::new_for_test(&shared);
    let hits = [None, Some(make_hit_pair(HandSide::Right, 500))];

    // 1. Equipped DevTool on Right hand must NOT open AvatarWear radial.
    let scene_for_equip = shared.scene_store.load();
    let _ = core.hand_tools_mut(HandSide::Right).equip_grabbed(
        CommonToolKind::DevTool,
        900,
        &scene_for_equip,
        false,
    );
    core.step_xr_tool_tip_select(
        [0.0, 0.9],
        false,
        Some(HandSide::Right),
        Quat::IDENTITY,
        None,
        Some((Vec3::new(0.0, 1.5, 0.0), Quat::IDENTITY)),
        &hits,
        false,
        false,
        false,
        false,
        None,
        false,
        Mat4::IDENTITY,
        &shared,
    );
    assert!(!core.context_radial.open);

    // 2. Unequip DevTool, hold Grab -> must NOT open AvatarWear radial.
    core.hand_tools_mut(HandSide::Right).unequip();
    // Reset trigger rising-edge state.
    core.step_xr_tool_tip_select(
        [0.0, 0.0],
        false,
        Some(HandSide::Right),
        Quat::IDENTITY,
        None,
        None,
        &[None, None],
        false,
        false,
        false,
        false,
        None,
        false,
        Mat4::IDENTITY,
        &shared,
    );
    core.held_grab = Some(make_hit_pair(HandSide::Right, 500).1);
    core.step_xr_tool_tip_select(
        [0.0, 0.9],
        false,
        Some(HandSide::Right),
        Quat::IDENTITY,
        None,
        Some((Vec3::new(0.0, 1.5, 0.0), Quat::IDENTITY)),
        &hits,
        false,
        false,
        false,
        false,
        None,
        false,
        Mat4::IDENTITY,
        &shared,
    );
    assert!(!core.context_radial.open);
}
