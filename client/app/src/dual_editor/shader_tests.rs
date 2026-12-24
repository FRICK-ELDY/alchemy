//! Unit tests for `ShaderRoot` / `ShaderNode` 3D spatial extraction, 7-type color palette,
//! cycle/type-mismatch warnings, Packed/hidden zero-cost guarantee, and dirty-skip (s-1052).

use std::collections::BTreeSet;

use alchemy_protocol::{edit_field_id, shader_mode};
use alchemy_shared_sim::shader_ast::{ShaderOp, ShaderValueType};
use alchemy_shared_sim::{
    ComponentId, ComponentKind, CrdtOp, EntityId, OpTimestamp, PropValue, SceneStore,
};
use glam::Vec3;

use super::colors::{
    shader_value_type_color_rgba, warning_badge_label, warning_color_rgba, DualNodeDomain,
    DualValueType, NodeWarningFlags, WARN_CYCLE_RGBA, WARN_TYPE_MISMATCH_RGBA,
};
use super::extract::extract_unpacked_graph;
use super::pack::DualEditorPacker;
use super::pick::pick_dual_editor;
use super::pose::PoseSource;
use crate::world_hit::Ray;

fn ts(n: u64) -> OpTimestamp {
    OpTimestamp {
        lamport: n,
        actor_id: 1,
    }
}

fn spawn_shader_root(
    store: &mut SceneStore,
    root_eid: EntityId,
    root_cid: ComponentId,
    unpacked: bool,
    t: &mut u64,
) {
    *t += 1;
    let _ = store.apply(CrdtOp::SpawnNode {
        node: root_eid,
        parent: None,
        ts: ts(*t),
    });
    *t += 1;
    let _ = store.apply(CrdtOp::AttachComponent {
        owner: root_eid,
        component_id: root_cid,
        kind: ComponentKind::ShaderRoot,
        ts: ts(*t),
    });
    for (k, v) in [
        (
            edit_field_id::SHADER_ROOT_MODE,
            PropValue::U32(shader_mode::DUAL_AST),
        ),
        (
            edit_field_id::SHADER_ROOT_UNPACKED,
            PropValue::Bool(unpacked),
        ),
    ] {
        *t += 1;
        let _ = store.apply(CrdtOp::SetComponentProperty {
            component_id: root_cid,
            prop_key: k,
            value: v,
            ts: ts(*t),
        });
    }
}

#[allow(clippy::too_many_arguments)]
fn spawn_shader_node(
    store: &mut SceneStore,
    root_eid: EntityId,
    eid: EntityId,
    cid: ComponentId,
    name: &str,
    op: ShaderOp,
    vt: ShaderValueType,
    inputs: [ComponentId; 4],
    pos: [f32; 3],
    t: &mut u64,
) {
    *t += 1;
    let _ = store.apply(CrdtOp::SpawnNode {
        node: eid,
        parent: Some(root_eid),
        ts: ts(*t),
    });
    for (k, v) in [
        (
            edit_field_id::NODE_NAME,
            PropValue::Bytes(name.as_bytes().to_vec()),
        ),
        (edit_field_id::POS_X, PropValue::F32(pos[0])),
        (edit_field_id::POS_Y, PropValue::F32(pos[1])),
        (edit_field_id::POS_Z, PropValue::F32(pos[2])),
    ] {
        *t += 1;
        let _ = store.apply(CrdtOp::SetProperty {
            node: eid,
            prop_key: k,
            value: v,
            ts: ts(*t),
        });
    }
    *t += 1;
    let _ = store.apply(CrdtOp::AttachComponent {
        owner: eid,
        component_id: cid,
        kind: ComponentKind::ShaderNode,
        ts: ts(*t),
    });
    for (k, v) in [
        (edit_field_id::SHADER_NODE_OP, PropValue::U32(op as u32)),
        (
            edit_field_id::SHADER_NODE_VALUE_TYPE,
            PropValue::U32(vt as u32),
        ),
        (
            edit_field_id::SHADER_NODE_IN_A,
            PropValue::ComponentRef(inputs[0]),
        ),
        (
            edit_field_id::SHADER_NODE_IN_B,
            PropValue::ComponentRef(inputs[1]),
        ),
        (
            edit_field_id::SHADER_NODE_IN_C,
            PropValue::ComponentRef(inputs[2]),
        ),
        (
            edit_field_id::SHADER_NODE_IN_D,
            PropValue::ComponentRef(inputs[3]),
        ),
    ] {
        *t += 1;
        let _ = store.apply(CrdtOp::SetComponentProperty {
            component_id: cid,
            prop_key: k,
            value: v,
            ts: ts(*t),
        });
    }
}

#[test]
fn all_seven_shader_value_types_have_distinct_colors_and_extract_cleanly() {
    let all_types = [
        ShaderValueType::Float,
        ShaderValueType::Vec2,
        ShaderValueType::Vec3,
        ShaderValueType::Vec4,
        ShaderValueType::Color,
        ShaderValueType::Texture2D,
        ShaderValueType::SurfaceOutput,
    ];
    let unique: BTreeSet<u32> = all_types
        .iter()
        .map(|&vt| shader_value_type_color_rgba(vt))
        .collect();
    assert_eq!(
        unique.len(),
        7,
        "all 7 ShaderValueType variants must map to distinct RGBA8 colors"
    );

    let mut store = SceneStore::new();
    let mut t = 0;
    spawn_shader_root(&mut store, 10, 100, true, &mut t);
    spawn_shader_node(
        &mut store,
        10,
        11,
        101,
        "tex",
        ShaderOp::ParamTexture,
        ShaderValueType::Texture2D,
        [0; 4],
        [0.0, 1.0, 0.0],
        &mut t,
    );
    spawn_shader_node(
        &mut store,
        10,
        12,
        102,
        "uv",
        ShaderOp::Uv0,
        ShaderValueType::Vec2,
        [0; 4],
        [0.0, 0.5, 0.0],
        &mut t,
    );
    spawn_shader_node(
        &mut store,
        10,
        13,
        103,
        "sample",
        ShaderOp::SampleTex2D,
        ShaderValueType::Color,
        [101, 102, 0, 0],
        [0.5, 1.0, 0.0],
        &mut t,
    );
    spawn_shader_node(
        &mut store,
        10,
        14,
        104,
        "out",
        ShaderOp::SurfaceOut,
        ShaderValueType::SurfaceOutput,
        [103, 0, 0, 0],
        [1.0, 1.0, 0.0],
        &mut t,
    );

    let extracted = extract_unpacked_graph(&store, PoseSource::StoreOnly);
    assert_eq!(extracted.nodes.len(), 4);
    assert_eq!(extracted.wires.len(), 3);
    assert!(extracted
        .nodes
        .iter()
        .all(|n| n.domain == DualNodeDomain::Shader && n.warnings.is_empty()));
    assert_eq!(
        extracted.nodes[3].value_type,
        DualValueType::Shader(ShaderValueType::SurfaceOutput)
    );

    let mut packer = DualEditorPacker::new();
    let r1 = packer.sync(&store, PoseSource::StoreOnly);
    assert!(r1.repacked);
    assert_eq!(r1.draw_call_count(), 3);
    assert_eq!(r1.wire_instances, 3);
    let gen1 = packer.gpu_generation();

    // Steady frame skips repacking and GPU upload.
    let r2 = packer.sync(&store, PoseSource::StoreOnly);
    assert!(!r2.repacked);
    assert_eq!(packer.gpu_generation(), gen1);
}

#[test]
fn shader_cycle_and_type_mismatch_nodes_emit_visual_warnings() {
    let mut store = SceneStore::new();
    let mut t = 0;
    spawn_shader_root(&mut store, 10, 100, true, &mut t);
    // Cycle pair: 101 <-> 102
    spawn_shader_node(
        &mut store,
        10,
        11,
        101,
        "cyc_a",
        ShaderOp::Add,
        ShaderValueType::Float,
        [102, 102, 0, 0],
        [0.0, 1.0, 0.0],
        &mut t,
    );
    spawn_shader_node(
        &mut store,
        10,
        12,
        102,
        "cyc_b",
        ShaderOp::Add,
        ShaderValueType::Float,
        [101, 101, 0, 0],
        [0.5, 1.0, 0.0],
        &mut t,
    );
    // Type mismatch: Float param wired into SurfaceOut.in_a (expects Color)
    spawn_shader_node(
        &mut store,
        10,
        13,
        103,
        "f_val",
        ShaderOp::ParamFloat,
        ShaderValueType::Float,
        [0; 4],
        [0.0, 0.4, 0.0],
        &mut t,
    );
    spawn_shader_node(
        &mut store,
        10,
        14,
        104,
        "bad_out",
        ShaderOp::SurfaceOut,
        ShaderValueType::SurfaceOutput,
        [103, 0, 0, 0],
        [0.5, 0.4, 0.0],
        &mut t,
    );

    let extracted = extract_unpacked_graph(&store, PoseSource::StoreOnly);
    let cyc_a = extracted
        .nodes
        .iter()
        .find(|n| n.component_id == 101)
        .unwrap_or_else(|| panic!("missing cyc_a"));
    assert!(cyc_a.warnings.contains(NodeWarningFlags::CYCLE));
    assert_eq!(warning_color_rgba(cyc_a.warnings), Some(WARN_CYCLE_RGBA));
    assert_eq!(warning_badge_label(cyc_a.warnings), Some("!CYCLE"));

    let bad_out = extracted
        .nodes
        .iter()
        .find(|n| n.component_id == 104)
        .unwrap_or_else(|| panic!("missing bad_out"));
    assert!(bad_out.warnings.contains(NodeWarningFlags::TYPE_MISMATCH));
    assert_eq!(
        warning_color_rgba(bad_out.warnings),
        Some(WARN_TYPE_MISMATCH_RGBA)
    );
    assert_eq!(warning_badge_label(bad_out.warnings), Some("!TYPE"));

    // Wires touching warned nodes carry warning flag.
    assert!(extracted.wires.iter().all(|w| w.warning));
}

#[test]
fn packed_shader_root_and_toggle_off_emit_zero_instances_zero_draws_and_zero_picks() {
    let mut store = SceneStore::new();
    let mut t = 0;
    spawn_shader_root(&mut store, 10, 100, false, &mut t);
    spawn_shader_node(
        &mut store,
        10,
        11,
        101,
        "c",
        ShaderOp::Const,
        ShaderValueType::Color,
        [0; 4],
        [0.0, 1.0, 0.0],
        &mut t,
    );

    let ray = Ray {
        origin: Vec3::new(0.0, 1.0, 1.0),
        dir: Vec3::NEG_Z,
    };

    // Packed: 0 instances, 0 draws, 0 pick hits, 0 physics/draw summary bits.
    let mut packer = DualEditorPacker::new();
    let packed_rep = packer.sync(&store, PoseSource::StoreOnly);
    assert_eq!(packed_rep.card_instances, 0);
    assert_eq!(packed_rep.wire_instances, 0);
    assert_eq!(packed_rep.label_instances, 0);
    assert_eq!(packed_rep.draw_call_count(), 0);
    assert!(pick_dual_editor(&store, PoseSource::StoreOnly, ray, true, None).is_none());
    assert_eq!(store.summary_attached_bits(10), 0);
    assert_eq!(store.summary_attached_bits(11), 0);

    // Unpack: becomes visible and pickable.
    t += 1;
    let _ = store.apply(CrdtOp::SetComponentProperty {
        component_id: 100,
        prop_key: edit_field_id::SHADER_ROOT_UNPACKED,
        value: PropValue::Bool(true),
        ts: ts(t),
    });
    let unpacked_rep = packer.sync(&store, PoseSource::StoreOnly);
    assert!(unpacked_rep.card_instances > 0);
    assert_eq!(unpacked_rep.draw_call_count(), 2); // cards + labels (0 wires)
    assert!(pick_dual_editor(&store, PoseSource::StoreOnly, ray, true, None).is_some());

    // Visibility toggle OFF: 0 instances, 0 draws, 0 pick hits.
    packer.set_visible(false);
    let hidden_rep = packer.sync(&store, PoseSource::StoreOnly);
    assert_eq!(hidden_rep.card_instances, 0);
    assert_eq!(hidden_rep.wire_instances, 0);
    assert_eq!(hidden_rep.label_instances, 0);
    assert_eq!(hidden_rep.draw_call_count(), 0);
    assert!(pick_dual_editor(&store, PoseSource::StoreOnly, ray, false, None).is_none());
}

#[test]
fn malformed_extract_channel_warns_four_input_ports_pick_and_shader_rev_repacks() {
    let mut store = SceneStore::new();
    let mut t = 0;
    spawn_shader_root(&mut store, 10, 100, true, &mut t);
    spawn_shader_node(
        &mut store,
        10,
        11,
        101,
        "uv_vec2",
        ShaderOp::Const,
        ShaderValueType::Vec2,
        [0; 4],
        [0.0, 1.0, 0.0],
        &mut t,
    );
    spawn_shader_node(
        &mut store,
        10,
        12,
        102,
        "bad_chan",
        ShaderOp::ExtractChannel,
        ShaderValueType::Float,
        [101, 0, 0, 0],
        [0.6, 1.0, 0.0],
        &mut t,
    );
    t += 1;
    let _ = store.apply(CrdtOp::SetComponentProperty {
        component_id: 102,
        prop_key: edit_field_id::SHADER_NODE_PARAM_U32,
        value: PropValue::U32(3),
        ts: ts(t),
    });
    spawn_shader_node(
        &mut store,
        10,
        13,
        103,
        "surface",
        ShaderOp::SurfaceOut,
        ShaderValueType::SurfaceOutput,
        [0; 4],
        [1.4, 1.0, 0.0],
        &mut t,
    );

    // 1. Out-of-range ExtractChannel (MalformedNode) sets TYPE_MISMATCH warning.
    let extracted = extract_unpacked_graph(&store, PoseSource::StoreOnly);
    let Some(bad) = extracted.nodes.iter().find(|n| n.component_id == 102) else {
        panic!("missing bad_chan node");
    };
    assert!(bad.warnings.contains(NodeWarningFlags::TYPE_MISMATCH));

    // 2. All 4 data input ports (slot 0..=3) on SurfaceOut are individually pickable.
    let surface_pose = crate::dual_editor::pose::NodeWorldPose {
        pos: Vec3::new(1.4, 1.0, 0.0),
        rot: glam::Quat::IDENTITY,
        scale: 1.0,
    };
    for slot in 0u8..4u8 {
        let port_pos = crate::dual_editor::pose::port_world_pos(
            surface_pose,
            crate::dual_editor::pose::data_input_port_local(slot, 4, 1.0),
        );
        let ray = Ray {
            origin: port_pos + Vec3::new(0.0, 0.0, 1.0),
            dir: Vec3::NEG_Z,
        };
        let hit = pick_dual_editor(&store, PoseSource::StoreOnly, ray, true, None);
        assert_eq!(
            hit.map(|h| (h.component_id, h.kind)),
            Some((
                103,
                crate::dual_editor::pick::DualEditorHitKind::Port(
                    crate::dual_editor::pick::DualEditorPort::DataIn(slot)
                )
            ))
        );
    }

    // 3. Steady frame skips repack; changing a ShaderNode property bumps shader_mutation_rev and repacks.
    let mut packer = DualEditorPacker::new();
    let rep1 = packer.sync(&store, PoseSource::StoreOnly);
    assert!(rep1.repacked);
    let rep2 = packer.sync(&store, PoseSource::StoreOnly);
    assert!(!rep2.repacked);
    t += 1;
    let _ = store.apply(CrdtOp::SetComponentProperty {
        component_id: 102,
        prop_key: edit_field_id::SHADER_NODE_PARAM_U32,
        value: PropValue::U32(1),
        ts: ts(t),
    });
    let rep3 = packer.sync(&store, PoseSource::StoreOnly);
    assert!(rep3.repacked);
}
