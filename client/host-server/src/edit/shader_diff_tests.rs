//! Host-server integration tests for Shader AST Diff Apply (s-1051):
//! two-phase `apply_spawn_prefab` -> `apply_batch`, `EDIT_SCENE` capability gate,
//! SoftLease conflict rejection, `SCENE_FLAG_LOCKED` ancestor protection lock,
//! external `Texture2D` reference preservation, and immediate `emit_wgsl` verification.

use std::sync::{Arc, RwLock};

use alchemy_protocol::edit_op::Op;
use alchemy_protocol::sim_capability::{EDIT_SCENE, OPERATE_INSPECTOR};
use alchemy_protocol::wire_crypto::SigningKey;
use alchemy_protocol::{edit_field_id, edit_reject, EditOp, EditProposal, SCENE_FLAG_LOCKED};
use alchemy_shared_sim::{
    emit_wgsl, extract_shader_root_graph, format_shader_root_dsl, parse_shader_dsl,
    plan_shader_text_diff, ComponentKind, CrdtOp, OpTimestamp, PropValue, ShaderMode,
    SHADER_ROOT_SCHEMA_VERSION_V1,
};

use super::acl::{edit_caps_allow_op_locked, op_blocked_by_protection_lock_locked};
use super::batch::apply_batch;
use super::commit::{classify_ops, BatchSubOp, OpKind, ReadyEdit};
use super::prefab::apply_spawn_prefab;
use crate::live_edit::{new_shared_live_edit, ReadyLiveEdit};
use crate::room_token::{RoomScene, SharedHostHttpAuth};

fn make_proposal(op_id: u64, ops: Vec<Op>) -> EditProposal {
    EditProposal {
        room_id: "r-s1051".into(),
        op_id,
        control_seq: op_id,
        ops: ops.into_iter().map(|op| EditOp { op: Some(op) }).collect(),
        ..Default::default()
    }
}

#[test]
fn shader_diff_two_phase_apply_acl_lock_soft_lease_and_wgsl_emit() -> anyhow::Result<()> {
    let live = new_shared_live_edit();
    let shared_scene = Arc::new(RwLock::new(RoomScene {
        revision: 1,
        entries: vec![],
        components: vec![],
        owner_sub: None,
        locomotion: None,
        entry_meta: Default::default(),
    }));
    let pop_key = SigningKey::from_bytes(&[9u8; 32]);
    let http_auth = SharedHostHttpAuth::new("tok".into(), pop_key.clone(), "owner-sub".into());

    // Seed a Texture2D entity (20) + comp (200) and a ShaderRoot entity (10) + comp (100).
    {
        let Ok(mut led) = live.lock() else {
            panic!("LiveEditLedger poisoned");
        };
        assert!(led.note_spawn_with_parent(10, 0, 0, [1.0; 4], "ShaderAsset".into()));
        assert!(led.note_spawn_with_parent(20, 0, 0, [1.0; 4], "MainTexAsset".into()));
        led.store_mut().apply_sparse(CrdtOp::AttachComponent {
            ts: OpTimestamp::new(10, 1),
            component_id: 100,
            owner: 10,
            kind: ComponentKind::ShaderRoot,
        });
        led.store_mut().apply_sparse(CrdtOp::SetComponentProperty {
            ts: OpTimestamp::new(11, 1),
            component_id: 100,
            prop_key: edit_field_id::SHADER_ROOT_MODE,
            value: PropValue::U32(ShaderMode::Pbs as u32),
        });
        led.store_mut().apply_sparse(CrdtOp::SetComponentProperty {
            ts: OpTimestamp::new(12, 1),
            component_id: 100,
            prop_key: edit_field_id::SHADER_ROOT_SCHEMA_VERSION,
            value: PropValue::U32(SHADER_ROOT_SCHEMA_VERSION_V1),
        });
        led.store_mut().apply_sparse(CrdtOp::AttachComponent {
            ts: OpTimestamp::new(13, 1),
            component_id: 200,
            owner: 20,
            kind: ComponentKind::Texture2D,
        });
    }

    // 1) Plan Phase A + Phase B for adding nodes referencing external Texture2D comp(200).
    let dsl_v1 = "\
param base_color: color = color(1.0, 0.9, 0.8, 1.0);
tex main_tex = comp(200);
let uv: vec2 = uv0();
let tex_col: color = sample_tex2d(main_tex, uv);
let final_col: color = tex_col * base_color;
surface {
    albedo: final_col,
}
";
    let plan = {
        let Ok(led) = live.lock() else {
            panic!("LiveEditLedger poisoned");
        };
        plan_shader_text_diff(led.store(), 10, dsl_v1)
            .map_err(|e| anyhow::anyhow!("plan v1 failed: {e}"))?
    };
    let Some(spawn_a) = plan.phase_a_spawn.clone() else {
        anyhow::bail!("expected Phase A EditSpawnPrefab");
    };

    // Capability gate: view-only (0) and inspector-only (OPERATE_INSPECTOR) denied; EDIT_SCENE allowed.
    {
        let Ok(led) = live.lock() else {
            panic!("LiveEditLedger poisoned");
        };
        let op_a = OpKind::SpawnPrefab(spawn_a.clone());
        assert!(!edit_caps_allow_op_locked(0, &op_a, &led));
        assert!(!edit_caps_allow_op_locked(OPERATE_INSPECTOR, &op_a, &led));
        assert!(edit_caps_allow_op_locked(EDIT_SCENE, &op_a, &led));
    }

    // SoftLease conflict on ShaderRoot (held by actor 99) rejects Phase A cleanly with SOFT_LEASE.
    {
        let Ok(mut led) = live.lock() else {
            panic!("LiveEditLedger poisoned");
        };
        assert!(led.try_acquire_soft_lease(10, 99).is_ok());
    }
    let prop_a_conflict = make_proposal(100, vec![Op::SpawnPrefab(spawn_a.clone())]);
    let (rej_a, ready_a) = apply_spawn_prefab(
        &prop_a_conflict,
        spawn_a.clone(),
        "r-s1051",
        "http://127.0.0.1:9",
        "tok",
        &pop_key,
        &http_auth,
        &shared_scene,
        &live,
        1,
    )?;
    assert!(ready_a.is_none());
    assert_eq!(
        rej_a.map(|c| c.reject_reason),
        Some(edit_reject::SOFT_LEASE)
    );

    // Execute Phase A as lease holder (actor 99).
    let prop_a = make_proposal(101, vec![Op::SpawnPrefab(spawn_a.clone())]);
    let (imm_a, ready_a) = apply_spawn_prefab(
        &prop_a,
        spawn_a,
        "r-s1051",
        "http://127.0.0.1:9",
        "tok",
        &pop_key,
        &http_auth,
        &shared_scene,
        &live,
        99,
    )?;
    assert!(imm_a.is_none());
    let dup_plan = match ready_a {
        Some(ReadyEdit::Live(ReadyLiveEdit::SpawnPrefab { plan, .. })) => plan,
        _ => anyhow::bail!("expected ReadyLiveEdit::SpawnPrefab"),
    };

    // Resolve Phase B from Phase A remap and execute via `apply_batch`.
    let ops_b = plan
        .resolve_phase_b_ops(&dup_plan.remap.entity_map, &dup_plan.remap.component_map)
        .map_err(|e| anyhow::anyhow!("resolve Phase B failed: {e}"))?;
    let prop_b = EditProposal {
        room_id: "r-s1051".into(),
        op_id: 102,
        control_seq: 102,
        ops: ops_b,
        ..Default::default()
    };
    let batch_items: Vec<BatchSubOp> =
        match classify_ops(&prop_b).map_err(|r| anyhow::anyhow!("classify_ops rejected: {r}"))? {
            OpKind::Batch(items) => items,
            OpKind::SetField(f) => vec![BatchSubOp::SetField(f)],
            _ => anyhow::bail!("unexpected OpKind for Phase B"),
        };
    let (imm_b, ready_b) = apply_batch(
        &prop_b,
        batch_items,
        &shared_scene,
        &live,
        99,
        "owner-sub",
        true,
    )?;
    assert!(
        imm_b
            .as_ref()
            .is_none_or(|c| c.reject_reason == edit_reject::NONE),
        "Phase B must succeed"
    );
    assert!(imm_b.is_some() || ready_b.is_some());

    // Verify roundtrip formatting, DualAst mode switch, Texture2D ref preservation, and WGSL emit.
    {
        let Ok(led) = live.lock() else {
            panic!("LiveEditLedger poisoned");
        };
        let graph = extract_shader_root_graph(led.store(), 10)
            .ok_or_else(|| anyhow::anyhow!("extract_shader_root_graph failed"))?;
        assert!(graph.is_valid());
        assert_eq!(graph.root.mode, ShaderMode::DualAst);
        let formatted = format_shader_root_dsl(led.store(), 10)
            .ok_or_else(|| anyhow::anyhow!("format_shader_root_dsl failed"))?;
        assert_eq!(
            parse_shader_dsl(&formatted).map_err(|e| anyhow::anyhow!("{e}"))?,
            parse_shader_dsl(dsl_v1).map_err(|e| anyhow::anyhow!("{e}"))?
        );
        let wgsl = emit_wgsl(&graph).map_err(|e| anyhow::anyhow!("emit_wgsl failed: {e:?}"))?;
        assert!(wgsl.wgsl.contains("fn fs_main"));
        assert_eq!(wgsl.texture_slot_count, 1);
    }

    // 2) SCENE_FLAG_LOCKED on ShaderRoot (10) blocks Co-Editor mutations on child ShaderNodes.
    let dsl_v2 = "\
param base_color: color = color(0.2, 0.4, 0.8, 1.0);
tex main_tex = comp(200);
let uv: vec2 = uv0();
let tex_col: color = sample_tex2d(main_tex, uv);
let final_col: color = tex_col * base_color;
surface {
    albedo: final_col,
}
";
    let plan_v2 = {
        let Ok(mut led) = live.lock() else {
            panic!("LiveEditLedger poisoned");
        };
        led.store_mut().apply_sparse(CrdtOp::SetProperty {
            ts: OpTimestamp::new(900, 1),
            node: 10,
            prop_key: edit_field_id::FLAGS,
            value: PropValue::U32(SCENE_FLAG_LOCKED),
        });
        plan_shader_text_diff(led.store(), 10, dsl_v2)
            .map_err(|e| anyhow::anyhow!("plan v2 failed: {e}"))?
    };
    assert!(plan_v2.phase_a_spawn.is_none());
    let ops_v2 = plan_v2
        .resolve_phase_b_ops(&[], &[])
        .map_err(|e| anyhow::anyhow!("resolve v2 failed: {e}"))?;
    let prop_v2 = EditProposal {
        room_id: "r-s1051".into(),
        op_id: 103,
        control_seq: 103,
        ops: ops_v2,
        ..Default::default()
    };
    let op_v2 =
        classify_ops(&prop_v2).map_err(|r| anyhow::anyhow!("classify_ops v2 rejected: {r}"))?;
    {
        let Ok(led) = live.lock() else {
            panic!("LiveEditLedger poisoned");
        };
        assert!(
            op_blocked_by_protection_lock_locked(&op_v2, &led),
            "Co-Editor edit to child ShaderNode under SCENE_FLAG_LOCKED ShaderRoot must be blocked"
        );
    }

    Ok(())
}
