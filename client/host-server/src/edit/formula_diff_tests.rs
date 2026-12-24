//! Host-server integration tests for Formula AST Diff Apply (s-912):
//! two-phase `apply_spawn_prefab` -> `apply_batch`, `EDIT_SCENE` capability gate,
//! SoftLease conflict rejection, `SCENE_FLAG_LOCKED` ancestor protection lock,
//! and immediate 60Hz `DualAstKernel` execution.

use std::sync::{Arc, RwLock};

use alchemy_protocol::edit_op::Op;
use alchemy_protocol::sim_capability::{EDIT_SCENE, OPERATE_INSPECTOR};
use alchemy_protocol::wire_crypto::SigningKey;
use alchemy_protocol::{edit_field_id, edit_reject, EditOp, EditProposal, SCENE_FLAG_LOCKED};
use alchemy_shared_sim::{
    format_formula_root_dsl, parse_formula_dsl, plan_formula_text_diff, ComponentKind, CrdtOp,
    DualAstKernel, OpTimestamp, PropValue,
};

use super::acl::{edit_caps_allow_op_locked, op_blocked_by_protection_lock_locked};
use super::batch::apply_batch;
use super::commit::{classify_ops, BatchSubOp, OpKind, ReadyEdit};
use super::prefab::apply_spawn_prefab;
use crate::live_edit::{new_shared_live_edit, ReadyLiveEdit};
use crate::room_token::{RoomScene, SharedHostHttpAuth};

fn make_proposal(op_id: u64, ops: Vec<Op>) -> EditProposal {
    EditProposal {
        room_id: "r-s912".into(),
        op_id,
        control_seq: op_id,
        ops: ops.into_iter().map(|op| EditOp { op: Some(op) }).collect(),
        ..Default::default()
    }
}

#[test]
fn formula_diff_two_phase_apply_acl_lock_soft_lease_and_kernel_exec() -> anyhow::Result<()> {
    let live = new_shared_live_edit();
    let shared_scene = Arc::new(RwLock::new(RoomScene {
        revision: 1,
        entries: vec![],
        components: vec![],
        owner_sub: None,
        locomotion: None,
        entry_meta: Default::default(),
    }));
    let pop_key = SigningKey::from_bytes(&[7u8; 32]);
    let http_auth = SharedHostHttpAuth::new("tok".into(), pop_key.clone(), "owner-sub".into());

    // Seed an external Light entity (20) + Light component (200) and a FormulaRoot entity (10) + comp (100).
    {
        let Ok(mut led) = live.lock() else {
            panic!("LiveEditLedger poisoned");
        };
        assert!(led.note_spawn_with_parent(10, 0, 0, [1.0; 4], "FormulaHost".into()));
        assert!(led.note_spawn_with_parent(20, 0, 0, [1.0; 4], "Lamp".into()));
        led.store_mut().apply_sparse(CrdtOp::AttachComponent {
            ts: OpTimestamp::new(10, 1),
            component_id: 100,
            owner: 10,
            kind: ComponentKind::FormulaRoot,
        });
        led.store_mut().apply_sparse(CrdtOp::SetComponentProperty {
            ts: OpTimestamp::new(11, 1),
            component_id: 100,
            prop_key: edit_field_id::FORMULA_ROOT_SCHEMA_VERSION,
            value: PropValue::U32(1),
        });
        led.store_mut().apply_sparse(CrdtOp::AttachComponent {
            ts: OpTimestamp::new(12, 1),
            component_id: 200,
            owner: 20,
            kind: ComponentKind::Light,
        });
        led.store_mut().apply_sparse(CrdtOp::SetComponentProperty {
            ts: OpTimestamp::new(13, 1),
            component_id: 200,
            prop_key: edit_field_id::LIGHT_COLOR_RGBA,
            value: PropValue::F32x4([1.0, 1.0, 1.0, 0.5]),
        });
    }

    // 1) Plan Phase A + Phase B for adding nodes that drive Lamp's Light intensity (W channel).
    let dsl_v1 = "\
var brightness: f32 = 3.5;
drive comp(200).LIGHT_COLOR_RGBA.w = brightness;
";
    let plan = {
        let Ok(led) = live.lock() else {
            panic!("LiveEditLedger poisoned");
        };
        plan_formula_text_diff(led.store(), 10, dsl_v1)
            .map_err(|e| anyhow::anyhow!("plan v1 failed: {e}"))?
    };
    let Some(spawn_a) = plan.phase_a_spawn.clone() else {
        anyhow::bail!("expected Phase A EditSpawnPrefab");
    };

    // Capability gate: view-only (0) and inspector-only (OPERATE_INSPECTOR) must be denied; EDIT_SCENE allowed.
    {
        let Ok(led) = live.lock() else {
            panic!("LiveEditLedger poisoned");
        };
        let op_a = OpKind::SpawnPrefab(spawn_a.clone());
        assert!(!edit_caps_allow_op_locked(0, &op_a, &led));
        assert!(!edit_caps_allow_op_locked(OPERATE_INSPECTOR, &op_a, &led));
        assert!(edit_caps_allow_op_locked(EDIT_SCENE, &op_a, &led));
    }

    // SoftLease conflict on FormulaRoot (held by actor 99) rejects Phase A cleanly with SOFT_LEASE.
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
        "r-s912",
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
        "r-s912",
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
        room_id: "r-s912".into(),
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

    // Verify AST roundtrip and immediate 60Hz DualAstKernel execution producing Ring 2 LightIntensity = 3.5.
    {
        let Ok(led) = live.lock() else {
            panic!("LiveEditLedger poisoned");
        };
        let formatted = format_formula_root_dsl(led.store(), 10)
            .ok_or_else(|| anyhow::anyhow!("format_formula_root_dsl failed"))?;
        assert_eq!(
            parse_formula_dsl(&formatted).map_err(|e| anyhow::anyhow!("{e}"))?,
            parse_formula_dsl(dsl_v1).map_err(|e| anyhow::anyhow!("{e}"))?
        );

        let mut kernel = DualAstKernel::default();
        let out = kernel.step_split(led.store(), 1.0 / 60.0);
        assert!(
            out.ring2.iter().any(|eff| matches!(
                eff,
                alchemy_shared_sim::VolatileRing2Effect::SetLightIntensityOverride {
                    component_id: 200,
                    intensity
                } if (*intensity - 3.5).abs() < 1e-4
            )),
            "DualAstKernel must execute newly applied FormulaGraph immediately (got {:?})",
            out.ring2
        );
    }

    // 2) SCENE_FLAG_LOCKED on FormulaRoot (10) blocks Co-Editor mutations on both root and child FormulaNodes.
    let dsl_v2 = "\
var brightness: f32 = 7.0;
drive comp(200).LIGHT_COLOR_RGBA.w = brightness;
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
        plan_formula_text_diff(led.store(), 10, dsl_v2)
            .map_err(|e| anyhow::anyhow!("plan v2 failed: {e}"))?
    };
    assert!(plan_v2.phase_a_spawn.is_none());
    let ops_v2 = plan_v2
        .resolve_phase_b_ops(&[], &[])
        .map_err(|e| anyhow::anyhow!("resolve v2 failed: {e}"))?;
    let prop_v2 = EditProposal {
        room_id: "r-s912".into(),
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
            "Co-Editor edit to child FormulaNode under SCENE_FLAG_LOCKED FormulaRoot must be blocked"
        );
    }

    Ok(())
}
