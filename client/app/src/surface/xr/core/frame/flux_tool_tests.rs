//! Unit tests for XR per-hand `FluxTool` equip and Context Radial action routing (s-1058).

use alchemy_shared_sim::{CrdtOp, OpTimestamp, SceneStore};

use super::super::XrFrameCore;
use crate::context_radial::HandSide;
use crate::scene::SharedState;
use crate::tools::CommonToolKind;

#[test]
fn xr_flux_tool_per_hand_equip_and_context_radial_actions_route_commands() {
    let shared = SharedState::new_for_test();
    // FormulaRoot 100 -> child FormulaNode 101.
    let mut store = SceneStore::default();
    assert!(store.seed_node(100, None));
    assert!(store.seed_node(101, Some(100)));
    assert!(store
        .apply(CrdtOp::AttachComponent {
            ts: OpTimestamp::new(10, 0),
            component_id: 2000,
            owner: 100,
            kind: alchemy_shared_sim::ComponentKind::FormulaRoot,
        })
        .is_success());
    assert!(store
        .apply(CrdtOp::AttachComponent {
            ts: OpTimestamp::new(11, 0),
            component_id: 2001,
            owner: 101,
            kind: alchemy_shared_sim::ComponentKind::FormulaNode,
        })
        .is_success());
    shared.scene_store.publish(store);

    let mut core = XrFrameCore::new_for_test(&shared);
    core.ui.state.room.worlds_in_room = true;
    core.ui.state.room.in_session_peer = true;
    core.ui.state.room.inventory_live_peer = true;

    let scene = shared.scene_store.load();
    let _ = core
        .hand_tools_mut(HandSide::Right)
        .equip(CommonToolKind::FluxTool, &scene, false);
    let _ = core
        .hand_tools_mut(HandSide::Right)
        .select_flux_node(Some(101));

    // Owner = Right hand: Context Radial exposes FluxTool actions enabled.
    core.context_radial.open = true;
    core.context_radial.owner = Some(HandSide::Right);
    let input = core.build_xr_context_items_input(&scene, &shared, None, None, false, false, false);
    assert_eq!(input.equipped_tool, Some(CommonToolKind::FluxTool));
    assert!(input.flux_can_edit);
    assert!(input.flux_has_pack_target);
    assert!(input.flux_can_set_packing_root);
    assert!(input.flux_has_selected_node);

    // Owner = Left hand (unequipped): does not see Right hand's FluxTool state.
    core.context_radial.owner = Some(HandSide::Left);
    let left_input =
        core.build_xr_context_items_input(&scene, &shared, None, None, false, false, false);
    assert_eq!(left_input.equipped_tool, None);
    assert!(!left_input.flux_has_selected_node);

    // Switch back to Right hand and exercise all 4 FluxTool Context Radial actions.
    core.context_radial.owner = Some(HandSide::Right);
    core.handle_xr_flux_open_node_browser(
        glam::Vec3::new(0.0, 1.6, 0.0),
        glam::Quat::IDENTITY,
        None,
        glam::Mat4::IDENTITY,
        &shared,
    );
    assert!(core.context_radial.status.contains("Node Browser"));

    core.handle_xr_flux_set_packing_root(&scene);
    assert_eq!(
        core.hand_tools(HandSide::Right).flux_packing_root(),
        Some(100)
    );

    core.handle_xr_flux_pack_unpack(&scene, &shared);
    core.handle_xr_flux_delete_node(&scene, &shared);
    assert_eq!(core.hand_tools(HandSide::Right).flux_selected_node(), None);

    let Ok(cmds) = shared.spatial_lens_commands.lock() else {
        panic!("spatial_lens_commands lock poisoned");
    };
    assert_eq!(cmds.len(), 3);
    assert!(matches!(
        cmds[0],
        crate::spatial_lens::SpatialLensCommand::SpawnSharedNodeBrowser {
            domain: alchemy_shared_sim::NodeDomain::Formula,
            category_hash: 0,
            ..
        }
    ));
    assert!(matches!(
        cmds[1],
        crate::spatial_lens::SpatialLensCommand::DualEditor(
            crate::dual_editor::DualEditorCommand::SetComponentField {
                entity_id: 100,
                component_id: 2000,
                field_id: alchemy_protocol::edit_field_id::FORMULA_ROOT_UNPACKED,
                ..
            }
        )
    ));
    assert!(matches!(
        cmds[2],
        crate::spatial_lens::SpatialLensCommand::Action(
            crate::spatial_lens::InspectorAction::DeleteNode { entity_id: 101 }
        )
    ));
    drop(cmds);

    // XR FluxTool Primary spatial spawn queues SpawnFormulaNodePrefab even when aiming at a
    // room collider (places node 0.25m in front of hit_t, clamped to 0.4..=3.0m).
    assert!(core.node_browser.state.select_node("formula.math.add"));
    assert!(core.try_spawn_xr_flux_node_at_hand(
        HandSide::Right,
        Some((glam::Vec3::new(0.0, 1.5, 0.0), glam::Quat::IDENTITY)),
        Some(2.0),
        glam::Mat4::IDENTITY,
        &shared,
    ));
    let Ok(cmds_after) = shared.spatial_lens_commands.lock() else {
        panic!("spatial_lens_commands lock poisoned");
    };
    assert_eq!(cmds_after.len(), 4);
    assert!(matches!(
        &cmds_after[3],
        crate::spatial_lens::SpatialLensCommand::SpawnFormulaNodePrefab(p)
            if p.parent_entity_id == 100 && p.nodes.len() == 1
    ));
}
