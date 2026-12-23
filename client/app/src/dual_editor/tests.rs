//! Unit tests for `dual_editor` (s-913): Zero-SubSlot packing, Packed/toggle-OFF zero draws,
//! all 7 `FormulaValueType` + Impulse colors, non-coplanar 3D Bezier control points & non-finite
//! fail-closed rejection, cycle / missing-ref / schema quarantine warnings, dirty skip, and
//! offline `wgpu::naga` shader validation.

use std::collections::HashSet;

use alchemy_protocol::edit_field_id;
use alchemy_shared_sim::dual_ast::{FormulaOp, FormulaValueType, MAX_LOGIC_NODES_PER_TICK};
use alchemy_shared_sim::{ComponentKind, CrdtOp, EntityId, OpTimestamp, PropValue, SceneStore};
use glam::{Quat, Vec3};

use super::colors::{
    value_type_color_rgba, warning_badge_label, warning_color_rgba, NodeWarningFlags,
    IMPULSE_COLOR_RGBA, WARN_CYCLE_RGBA, WARN_MISSING_REF_RGBA, WARN_QUARANTINED_RGBA,
};
use super::extract::extract_unpacked_graph;
use super::gpu::{validate_card_wgsl, validate_label_wgsl, validate_wire_wgsl};
use super::instances::{
    DualEditorFrameUniforms, GpuLabelGlyphInstance, GpuNodeCardInstance, GpuWireInstance,
    CARD_KIND_BODY, CARD_KIND_WARNING_BADGE, WIRE_FLAG_FEEDBACK, WIRE_FLAG_IMPULSE,
    WIRE_FLAG_WARNING,
};
use super::pack::DualEditorPacker;
use super::pose::{compute_bezier_controls, PoseSource, CARD_HEIGHT_M, CARD_WIDTH_M};

fn set_prop(store: &mut SceneStore, ts: &mut u64, eid: EntityId, field: u32, val: PropValue) {
    *ts += 1;
    let _ = store.apply_sparse(CrdtOp::SetProperty {
        ts: OpTimestamp::new(*ts, 1),
        node: eid,
        prop_key: field,
        value: val,
    });
}

fn set_comp_prop(store: &mut SceneStore, ts: &mut u64, cid: u64, field: u32, val: PropValue) {
    *ts += 1;
    let _ = store.apply_sparse(CrdtOp::SetComponentProperty {
        ts: OpTimestamp::new(*ts, 1),
        component_id: cid,
        prop_key: field,
        value: val,
    });
}

fn add_root(
    store: &mut SceneStore,
    ts: &mut u64,
    root_eid: EntityId,
    root_cid: u64,
    unpacked: bool,
) {
    assert!(store.seed_node(root_eid, None));
    *ts += 1;
    let _ = store.apply_sparse(CrdtOp::AttachComponent {
        ts: OpTimestamp::new(*ts, 1),
        owner: root_eid,
        component_id: root_cid,
        kind: ComponentKind::FormulaRoot,
    });
    set_comp_prop(
        store,
        ts,
        root_cid,
        edit_field_id::FORMULA_ROOT_UNPACKED,
        PropValue::Bool(unpacked),
    );
}

#[allow(clippy::too_many_arguments)]
fn add_node(
    store: &mut SceneStore,
    ts: &mut u64,
    root_eid: EntityId,
    eid: EntityId,
    cid: u64,
    name: &str,
    op: FormulaOp,
    value_type: FormulaValueType,
    pos: [f32; 3],
) {
    assert!(store.seed_node(eid, Some(root_eid)));
    set_prop(
        store,
        ts,
        eid,
        edit_field_id::NODE_NAME,
        PropValue::Bytes(name.as_bytes().to_vec()),
    );
    set_prop(store, ts, eid, edit_field_id::POS_X, PropValue::F32(pos[0]));
    set_prop(store, ts, eid, edit_field_id::POS_Y, PropValue::F32(pos[1]));
    set_prop(store, ts, eid, edit_field_id::POS_Z, PropValue::F32(pos[2]));
    *ts += 1;
    let _ = store.apply_sparse(CrdtOp::AttachComponent {
        ts: OpTimestamp::new(*ts, 1),
        owner: eid,
        component_id: cid,
        kind: ComponentKind::FormulaNode,
    });
    set_comp_prop(
        store,
        ts,
        cid,
        edit_field_id::FORMULA_NODE_OP,
        PropValue::U32(op as u32),
    );
    set_comp_prop(
        store,
        ts,
        cid,
        edit_field_id::FORMULA_NODE_VALUE_TYPE,
        PropValue::U32(value_type as u32),
    );
}

#[test]
fn wgsl_shaders_naga_validate() {
    if let Err(err) = validate_card_wgsl() {
        panic!("node_card.wgsl naga validation failed: {err}");
    }
    if let Err(err) = validate_wire_wgsl() {
        panic!("bezier_wire.wgsl naga validation failed: {err}");
    }
    if let Err(err) = validate_label_wgsl() {
        panic!("msdf_label.wgsl naga validation failed: {err}");
    }
}

#[test]
fn gpu_instance_structs_keep_16_byte_alignment() {
    assert_eq!(std::mem::size_of::<GpuNodeCardInstance>() % 16, 0);
    assert_eq!(std::mem::size_of::<GpuWireInstance>() % 16, 0);
    assert_eq!(std::mem::size_of::<GpuLabelGlyphInstance>() % 16, 0);
    assert_eq!(std::mem::size_of::<DualEditorFrameUniforms>() % 16, 0);
}

#[test]
fn packed_graph_and_visibility_toggle_off_emit_zero_instances_and_zero_draws() {
    let mut store = SceneStore::new();
    let mut ts = 0u64;
    // Packed root (FORMULA_ROOT_UNPACKED = false).
    add_root(&mut store, &mut ts, 10, 100, false);
    add_node(
        &mut store,
        &mut ts,
        10,
        11,
        101,
        "a",
        FormulaOp::Const,
        FormulaValueType::F32,
        [0.0, 1.0, 0.0],
    );
    add_node(
        &mut store,
        &mut ts,
        10,
        12,
        102,
        "b",
        FormulaOp::Neg,
        FormulaValueType::F32,
        [0.5, 1.0, 0.0],
    );
    set_comp_prop(
        &mut store,
        &mut ts,
        102,
        edit_field_id::FORMULA_NODE_IN_A,
        PropValue::ComponentRef(101),
    );

    let mut packer = DualEditorPacker::new();
    let rep_packed = packer.sync(&store, PoseSource::StoreOnly);
    assert_eq!(rep_packed.card_instances, 0);
    assert_eq!(rep_packed.wire_instances, 0);
    assert_eq!(rep_packed.label_instances, 0);
    assert_eq!(rep_packed.draw_call_count(), 0);
    assert!(packer.is_empty());

    // Unpack root -> emits cards, wires, labels (3 constant draw calls).
    set_comp_prop(
        &mut store,
        &mut ts,
        100,
        edit_field_id::FORMULA_ROOT_UNPACKED,
        PropValue::Bool(true),
    );
    let rep_unpacked = packer.sync(&store, PoseSource::StoreOnly);
    assert!(rep_unpacked.repacked);
    assert!(rep_unpacked.card_instances > 0);
    assert_eq!(rep_unpacked.wire_instances, 1);
    assert!(rep_unpacked.label_instances > 0);
    assert_eq!(rep_unpacked.draw_call_count(), 3);
    assert_eq!(packer.draw_call_count(), 3);

    // Client visibility toggle OFF -> 0 instances and 0 draw calls.
    packer.set_visible(false);
    assert!(!packer.is_visible());
    let rep_off = packer.sync(&store, PoseSource::StoreOnly);
    assert_eq!(rep_off.card_instances, 0);
    assert_eq!(rep_off.wire_instances, 0);
    assert_eq!(rep_off.label_instances, 0);
    assert_eq!(rep_off.draw_call_count(), 0);
    assert_eq!(packer.draw_call_count(), 0);
}

#[test]
fn all_seven_value_types_and_impulse_have_distinct_colors_and_lanes() {
    let all_types = [
        FormulaValueType::Bool,
        FormulaValueType::I32,
        FormulaValueType::F32,
        FormulaValueType::Vec3,
        FormulaValueType::Quat,
        FormulaValueType::EntityRef,
        FormulaValueType::ComponentRef,
    ];
    let mut colors = HashSet::new();
    for ty in all_types {
        let c = value_type_color_rgba(ty);
        assert_ne!(c >> 24, 0, "type {ty:?} must have non-zero alpha");
        assert!(
            colors.insert(c),
            "type {ty:?} color collided with another FormulaValueType"
        );
    }
    assert!(
        colors.insert(IMPULSE_COLOR_RGBA),
        "Impulse lane color must be distinct from all 7 Dataflow value types"
    );

    // Build an unpacked graph containing Dataflow + Impulse + SetVar->StateVar Feedback edges.
    let mut store = SceneStore::new();
    let mut ts = 0u64;
    add_root(&mut store, &mut ts, 1, 10, true);
    add_node(
        &mut store,
        &mut ts,
        1,
        2,
        20,
        "btn",
        FormulaOp::OnButtonPress,
        FormulaValueType::Bool,
        [0.0, 1.0, 0.0],
    );
    add_node(
        &mut store,
        &mut ts,
        1,
        3,
        21,
        "door",
        FormulaOp::StateVar,
        FormulaValueType::Bool,
        [0.4, 1.0, 0.0],
    );
    add_node(
        &mut store,
        &mut ts,
        1,
        4,
        22,
        "inv",
        FormulaOp::Not,
        FormulaValueType::Bool,
        [0.8, 1.0, 0.0],
    );
    add_node(
        &mut store,
        &mut ts,
        1,
        5,
        23,
        "set_door",
        FormulaOp::SetVar,
        FormulaValueType::Bool,
        [1.2, 1.0, 0.0],
    );
    set_comp_prop(
        &mut store,
        &mut ts,
        22,
        edit_field_id::FORMULA_NODE_IN_A,
        PropValue::ComponentRef(21),
    );
    set_comp_prop(
        &mut store,
        &mut ts,
        23,
        edit_field_id::FORMULA_NODE_IN_A,
        PropValue::ComponentRef(22),
    );
    set_comp_prop(
        &mut store,
        &mut ts,
        23,
        edit_field_id::FORMULA_NODE_IMPULSE_IN,
        PropValue::ComponentRef(20),
    );
    set_comp_prop(
        &mut store,
        &mut ts,
        23,
        edit_field_id::FORMULA_NODE_TARGET_COMPONENT,
        PropValue::ComponentRef(21),
    );

    let mut packer = DualEditorPacker::new();
    let rep = packer.sync(&store, PoseSource::StoreOnly);
    // 2 Dataflow wires (door->inv, inv->set_door) + 1 Impulse wire (btn->set_door) + 1 Feedback (set_door->door).
    assert_eq!(rep.wire_instances, 4);
    let dataflow_count = packer
        .wires()
        .iter()
        .filter(|w| (w.flags & WIRE_FLAG_IMPULSE) == 0)
        .count();
    let impulse_only_count = packer
        .wires()
        .iter()
        .filter(|w| (w.flags & WIRE_FLAG_IMPULSE) != 0 && (w.flags & WIRE_FLAG_FEEDBACK) == 0)
        .count();
    let feedback_count = packer
        .wires()
        .iter()
        .filter(|w| (w.flags & WIRE_FLAG_FEEDBACK) != 0)
        .count();
    assert_eq!(dataflow_count, 2);
    assert_eq!(impulse_only_count, 1);
    assert_eq!(feedback_count, 1);
}

#[test]
fn non_coplanar_bezier_controls_and_non_finite_fail_closed() {
    let p0 = Vec3::new(0.0, 1.0, 0.0);
    let p3 = Vec3::new(0.8, 1.5, -0.6);
    let r0 = Quat::from_rotation_y(0.5);
    let r3 = Quat::from_rotation_x(-0.4) * Quat::from_rotation_y(-0.3);

    let Some((c0, c1, c2, c3)) = compute_bezier_controls(p0, r0, p3, r3) else {
        panic!("valid non-coplanar 3D ports must yield finite cubic Bezier controls");
    };
    assert_eq!(c0, p0);
    assert_eq!(c3, p3);
    assert!(c1.is_finite() && c2.is_finite());
    // Control points must depart along rotated port tangents (non-coplanar in Z/Y).
    assert!((c1 - p0).length() >= 0.06);
    assert!((c2 - p3).length() >= 0.06);

    // Non-finite inputs fail closed to None.
    assert!(compute_bezier_controls(Vec3::new(f32::NAN, 0.0, 0.0), r0, p3, r3).is_none());
    assert!(compute_bezier_controls(p0, r0, Vec3::new(0.0, f32::INFINITY, 0.0), r3).is_none());
    assert!(
        compute_bezier_controls(p0, Quat::from_xyzw(f32::NAN, 0.0, 0.0, 1.0), p3, r3).is_none()
    );
}

#[test]
fn cycle_missing_ref_and_quarantined_nodes_emit_visual_warnings() {
    let mut store = SceneStore::new();
    let mut ts = 0u64;
    add_root(&mut store, &mut ts, 1, 10, true);

    // 1. Dataflow cycle: 20 <-> 21.
    add_node(
        &mut store,
        &mut ts,
        1,
        2,
        20,
        "cyc_a",
        FormulaOp::Add,
        FormulaValueType::F32,
        [0.0, 1.0, 0.0],
    );
    add_node(
        &mut store,
        &mut ts,
        1,
        3,
        21,
        "cyc_b",
        FormulaOp::Add,
        FormulaValueType::F32,
        [0.5, 1.0, 0.0],
    );
    set_comp_prop(
        &mut store,
        &mut ts,
        20,
        edit_field_id::FORMULA_NODE_IN_A,
        PropValue::ComponentRef(21),
    );
    set_comp_prop(
        &mut store,
        &mut ts,
        21,
        edit_field_id::FORMULA_NODE_IN_A,
        PropValue::ComponentRef(20),
    );

    // 2. Missing target reference: component 9999 does not exist.
    add_node(
        &mut store,
        &mut ts,
        1,
        4,
        22,
        "broken_sink",
        FormulaOp::DriveField,
        FormulaValueType::F32,
        [1.0, 1.0, 0.0],
    );
    set_comp_prop(
        &mut store,
        &mut ts,
        22,
        edit_field_id::FORMULA_NODE_TARGET_COMPONENT,
        PropValue::ComponentRef(9999),
    );

    // 3. Quarantined node: unknown FormulaOp discriminant 999.
    assert!(store.seed_node(5, Some(1)));
    set_prop(
        &mut store,
        &mut ts,
        5,
        edit_field_id::POS_X,
        PropValue::F32(1.5),
    );
    ts += 1;
    let _ = store.apply_sparse(CrdtOp::AttachComponent {
        ts: OpTimestamp::new(ts, 1),
        owner: 5,
        component_id: 23,
        kind: ComponentKind::FormulaNode,
    });
    set_comp_prop(
        &mut store,
        &mut ts,
        23,
        edit_field_id::FORMULA_NODE_OP,
        PropValue::U32(999),
    );

    let extracted = extract_unpacked_graph(&store, PoseSource::StoreOnly);
    let find = |cid: u64| -> NodeWarningFlags {
        match extracted.nodes.iter().find(|n| n.component_id == cid) {
            Some(n) => n.warnings,
            None => panic!("expected extracted node {cid}"),
        }
    };
    assert!(find(20).contains(NodeWarningFlags::CYCLE));
    assert!(find(21).contains(NodeWarningFlags::CYCLE));
    assert!(find(22).contains(NodeWarningFlags::MISSING_REF));
    assert!(find(23).contains(NodeWarningFlags::QUARANTINED));

    assert_eq!(warning_color_rgba(find(20)), Some(WARN_CYCLE_RGBA));
    assert_eq!(warning_color_rgba(find(22)), Some(WARN_MISSING_REF_RGBA));
    assert_eq!(warning_color_rgba(find(23)), Some(WARN_QUARANTINED_RGBA));
    assert_eq!(warning_badge_label(find(20)), Some("!CYCLE"));
    assert_eq!(warning_badge_label(find(22)), Some("!REF"));
    assert_eq!(warning_badge_label(find(23)), Some("!SCHEMA"));

    let mut packer = DualEditorPacker::new();
    let _ = packer.sync(&store, PoseSource::StoreOnly);
    let badge_count = packer
        .cards()
        .iter()
        .filter(|c| c.kind_flags == CARD_KIND_WARNING_BADGE)
        .count();
    assert_eq!(
        badge_count, 4,
        "all 4 warned nodes must emit warning badges"
    );
    assert!(
        packer
            .wires()
            .iter()
            .all(|w| (w.flags & WIRE_FLAG_WARNING) != 0),
        "cycle wires must carry WIRE_FLAG_WARNING"
    );
}

#[test]
fn hundred_node_unpacked_graph_zero_subslot_and_dirty_skip() {
    let mut store = SceneStore::new();
    let mut ts = 0u64;
    add_root(&mut store, &mut ts, 1, 10, true);

    let mut prev_cid = 0u64;
    for i in 0..100u32 {
        let eid = 100 + i;
        let cid = u64::from(1000 + i);
        let ty = match FormulaValueType::from_u32(i % 7) {
            Some(t) => t,
            None => FormulaValueType::F32,
        };
        let op = if i == 0 {
            FormulaOp::Const
        } else {
            FormulaOp::Add
        };
        add_node(
            &mut store,
            &mut ts,
            1,
            eid,
            cid,
            &format!("n{i}"),
            op,
            ty,
            [(i % 10) as f32 * 0.4, (i / 10) as f32 * 0.25, 0.0],
        );
        if prev_cid != 0 {
            set_comp_prop(
                &mut store,
                &mut ts,
                cid,
                edit_field_id::FORMULA_NODE_IN_A,
                PropValue::ComponentRef(prev_cid),
            );
        }
        prev_cid = cid;
    }

    let entities_before = store.len();
    let comps_before = store.components_of_kind(ComponentKind::FormulaNode).count();
    let canvas_before = store.components_of_kind(ComponentKind::Canvas).count();
    assert_eq!(entities_before, 101);
    assert_eq!(comps_before, 100);
    assert_eq!(canvas_before, 0);

    let mut packer = DualEditorPacker::new();
    let r1 = packer.sync(&store, PoseSource::StoreOnly);
    assert!(r1.repacked);
    assert_eq!(r1.draw_call_count(), 3);
    assert_eq!(r1.wire_instances, 99);
    let body_cards = packer
        .cards()
        .iter()
        .filter(|c| c.kind_flags == CARD_KIND_BODY)
        .count();
    assert_eq!(body_cards, 100);

    // Zero-SubSlot guarantee: SceneStore entity & component counts did not change.
    assert_eq!(store.len(), entities_before);
    assert_eq!(
        store.components_of_kind(ComponentKind::FormulaNode).count(),
        comps_before
    );
    assert_eq!(store.components_of_kind(ComponentKind::Canvas).count(), 0);

    // Steady frame (unchanged graph & unchanged transforms) -> dirty skip, same gpu_generation.
    let gen1 = packer.gpu_generation();
    let r2 = packer.sync(&store, PoseSource::StoreOnly);
    assert!(!r2.repacked, "steady frame must skip repacking");
    assert_eq!(packer.gpu_generation(), gen1);

    // Mutate one node's 3D position -> must detect transform change and repack.
    set_prop(
        &mut store,
        &mut ts,
        100,
        edit_field_id::POS_Y,
        PropValue::F32(2.5),
    );
    let r3 = packer.sync(&store, PoseSource::StoreOnly);
    assert!(r3.repacked, "transform change must trigger repack");
    assert_ne!(packer.gpu_generation(), gen1);
}

#[test]
fn respects_max_logic_nodes_per_tick_budget() {
    let mut store = SceneStore::new();
    let mut ts = 0u64;
    add_root(&mut store, &mut ts, 1, 10, true);
    let total = (MAX_LOGIC_NODES_PER_TICK + 20) as u32;
    for i in 0..total {
        add_node(
            &mut store,
            &mut ts,
            1,
            100 + i,
            u64::from(1000 + i),
            "n",
            FormulaOp::Const,
            FormulaValueType::F32,
            [i as f32 * 0.1, 0.0, 0.0],
        );
    }
    let extracted = extract_unpacked_graph(&store, PoseSource::StoreOnly);
    assert_eq!(extracted.nodes.len(), MAX_LOGIC_NODES_PER_TICK);
}

#[test]
fn msdf_label_glyphs_fit_within_card_metric_dimensions() {
    let mut store = SceneStore::new();
    let mut ts = 0u64;
    add_root(&mut store, &mut ts, 1, 10, true);
    let node_pos = [1.0, 2.0, -3.0];
    add_node(
        &mut store,
        &mut ts,
        1,
        2,
        20,
        "door_open",
        FormulaOp::StateVar,
        FormulaValueType::Bool,
        node_pos,
    );

    let mut packer = DualEditorPacker::new();
    let rep = packer.sync(&store, PoseSource::StoreOnly);
    assert!(rep.label_instances > 0);
    for g in packer.labels() {
        let w = g.right_width[3];
        let h = g.up_height[3];
        assert!(
            w > 0.0 && w < 0.04,
            "glyph width {w}m must be meter-scaled (not clamped to 1.0px)"
        );
        assert!(
            h > 0.0 && h < 0.04,
            "glyph height {h}m must be meter-scaled (not clamped to 1.0px)"
        );
        let dx = (g.world_pos_pad[0] - node_pos[0]).abs();
        let dy = (g.world_pos_pad[1] - node_pos[1]).abs();
        assert!(
            dx <= CARD_WIDTH_M * 0.6,
            "glyph X offset {dx}m exceeded card half-width"
        );
        assert!(
            dy <= CARD_HEIGHT_M * 0.6,
            "glyph Y offset {dy}m exceeded card half-height"
        );
    }
}

#[test]
fn s1057_display_node_renders_msdf_value_in_3_draw_calls_with_zero_ring1_and_packed_zero_cost() {
    let mut store = SceneStore::new();
    let mut ts = 0u64;
    add_root(&mut store, &mut ts, 1, 10, true);
    add_node(
        &mut store,
        &mut ts,
        1,
        2,
        20,
        "speed",
        FormulaOp::Const,
        FormulaValueType::F32,
        [0.0, 1.0, 0.0],
    );
    set_comp_prop(
        &mut store,
        &mut ts,
        20,
        edit_field_id::FORMULA_NODE_CONST_F32X4,
        PropValue::F32x4([42.25, 0.0, 0.0, 0.0]),
    );
    add_node(
        &mut store,
        &mut ts,
        1,
        3,
        30,
        "watch",
        FormulaOp::Display,
        FormulaValueType::F32,
        [0.5, 1.0, 0.0],
    );
    set_comp_prop(
        &mut store,
        &mut ts,
        30,
        edit_field_id::FORMULA_NODE_IN_A,
        PropValue::ComponentRef(20),
    );

    let rev_before = store.logic_mutation_rev();
    let extracted = extract_unpacked_graph(&store, PoseSource::StoreOnly);
    assert_eq!(store.logic_mutation_rev(), rev_before);
    let disp = extracted.nodes.iter().find(|n| n.component_id == 30);
    assert_eq!(
        disp.and_then(|n| n.display_value),
        Some(alchemy_shared_sim::FormulaValue::F32(42.25))
    );

    let mut packer = DualEditorPacker::new();
    let rep = packer.sync(&store, PoseSource::StoreOnly);
    assert!(rep.repacked);
    assert_eq!(rep.draw_call_count(), 3);
    assert!(rep.label_instances > 0);
    assert_eq!(store.logic_mutation_rev(), rev_before);

    // Mutate Const value -> dirty signature detects Display value change and repacks.
    set_comp_prop(
        &mut store,
        &mut ts,
        20,
        edit_field_id::FORMULA_NODE_CONST_F32X4,
        PropValue::F32x4([99.5, 0.0, 0.0, 0.0]),
    );
    let rep2 = packer.sync(&store, PoseSource::StoreOnly);
    assert!(rep2.repacked);

    // Pack the FormulaRoot -> 0 instances / 0 draw calls.
    set_comp_prop(
        &mut store,
        &mut ts,
        10,
        edit_field_id::FORMULA_ROOT_UNPACKED,
        PropValue::Bool(false),
    );
    let rep_packed = packer.sync(&store, PoseSource::StoreOnly);
    assert_eq!(rep_packed.draw_call_count(), 0);
    assert_eq!(rep_packed.card_instances, 0);
    assert_eq!(rep_packed.wire_instances, 0);
    assert_eq!(rep_packed.label_instances, 0);
}

#[test]
fn s1057_if_dual_impulse_outputs_have_distinct_anchors_and_pick_both_slots() {
    use super::colors::WireLane;
    use super::pick::{pick_in_extracted, DualEditorHitKind, DualEditorPort};
    use super::pose::{impulse_output_port_local_slot, port_world_pos};
    use crate::world_hit::Ray;

    let mut store = SceneStore::new();
    let mut ts = 0u64;
    add_root(&mut store, &mut ts, 1, 10, true);
    add_node(
        &mut store,
        &mut ts,
        1,
        2,
        20,
        "branch",
        FormulaOp::If,
        FormulaValueType::Bool,
        [0.0, 1.0, 0.0],
    );
    add_node(
        &mut store,
        &mut ts,
        1,
        3,
        30,
        "true_set",
        FormulaOp::SetVar,
        FormulaValueType::I32,
        [0.6, 1.2, 0.0],
    );
    add_node(
        &mut store,
        &mut ts,
        1,
        4,
        40,
        "false_set",
        FormulaOp::SetVar,
        FormulaValueType::I32,
        [0.6, 0.8, 0.0],
    );
    set_comp_prop(
        &mut store,
        &mut ts,
        30,
        edit_field_id::FORMULA_NODE_IMPULSE_IN,
        PropValue::ComponentRef(20),
    );
    set_comp_prop(
        &mut store,
        &mut ts,
        30,
        edit_field_id::FORMULA_NODE_IMPULSE_IN_SLOT,
        PropValue::U32(0),
    );
    set_comp_prop(
        &mut store,
        &mut ts,
        40,
        edit_field_id::FORMULA_NODE_IMPULSE_IN,
        PropValue::ComponentRef(20),
    );
    set_comp_prop(
        &mut store,
        &mut ts,
        40,
        edit_field_id::FORMULA_NODE_IMPULSE_IN_SLOT,
        PropValue::U32(1),
    );

    let extracted = extract_unpacked_graph(&store, PoseSource::StoreOnly);
    let imp_wires: Vec<_> = extracted
        .wires
        .iter()
        .filter(|w| w.lane == WireLane::Impulse)
        .collect();
    assert_eq!(imp_wires.len(), 2);
    assert!(
        (imp_wires[0].p0.y - imp_wires[1].p0.y).abs() > 0.02,
        "slot 0 and slot 1 Impulse wires must originate from distinct non-overlapping anchors"
    );

    // Ray-pick both slot 0 (ImpulseOut) and slot 1 (ImpulseOutAlt) on the If node.
    let Some(if_node) = extracted.nodes.iter().find(|n| n.component_id == 20) else {
        panic!("missing If node");
    };
    let p0 = port_world_pos(
        if_node.pose,
        impulse_output_port_local_slot(0, 2, if_node.pose.scale),
    );
    let p1 = port_world_pos(
        if_node.pose,
        impulse_output_port_local_slot(1, 2, if_node.pose.scale),
    );
    let hit0 = pick_in_extracted(
        &extracted,
        Ray {
            origin: p0 + glam::Vec3::new(0.0, 0.0, 1.0),
            dir: glam::Vec3::NEG_Z,
        },
    );
    let hit1 = pick_in_extracted(
        &extracted,
        Ray {
            origin: p1 + glam::Vec3::new(0.0, 0.0, 1.0),
            dir: glam::Vec3::NEG_Z,
        },
    );
    assert_eq!(
        hit0.map(|h| h.kind),
        Some(DualEditorHitKind::Port(DualEditorPort::ImpulseOut))
    );
    assert_eq!(
        hit1.map(|h| h.kind),
        Some(DualEditorHitKind::Port(DualEditorPort::ImpulseOutAlt))
    );
}
