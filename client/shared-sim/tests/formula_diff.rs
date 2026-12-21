//! Integration tests for Formula text DSL ⇄ `FormulaRoot` child-Slot AST Diff Apply (s-912).

use std::collections::BTreeMap;

use alchemy_protocol::edit_op::Op;
use alchemy_protocol::{edit_field_id, EditOp, EditSpawnPrefab, MAX_EDIT_BATCH_OPS};
use alchemy_shared_sim::{
    apply_duplicate_plan_sparse, extract_formula_root_graph, format_formula_dsl,
    format_formula_root_dsl, lookup_field_spec, parse_formula_dsl, plan_formula_create_new_root,
    plan_formula_diff_for_existing_root, plan_formula_text_diff, remap_subtree_with_fixed_map,
    subtree_prefab_from_edit_spawn_prefab, ComponentId, ComponentKind, CrdtOp, EntityId,
    ExternalRefPolicy, FormulaDiffError, FormulaDslErrorKind, FormulaOp, FormulaValueType,
    OpTimestamp, PropValue, SceneStore, FORMULA_ROOT_SCHEMA_VERSION_V1, TRASH_ENTITY_ID,
};

type SpawnRemapResult = (
    EntityId,
    Vec<(EntityId, EntityId)>,
    Vec<(ComponentId, ComponentId)>,
);

struct TestApplier {
    store: SceneStore,
    lamport: u64,
    next_eid: EntityId,
    next_cid: ComponentId,
    /// Simulated 3D positions per child Slot to verify transform preservation across Diff Apply.
    positions: BTreeMap<EntityId, [f64; 3]>,
}

impl TestApplier {
    fn new() -> Self {
        Self {
            store: SceneStore::default(),
            lamport: 1,
            next_eid: 100,
            next_cid: 1000,
            positions: BTreeMap::new(),
        }
    }

    fn next_ts(&mut self) -> OpTimestamp {
        self.lamport += 1;
        OpTimestamp::new(self.lamport, 1)
    }

    fn spawn_formula_root(&mut self) -> EntityId {
        let root_eid = self.next_eid;
        self.next_eid += 1;
        let root_cid = self.next_cid;
        self.next_cid += 1;
        let ts = self.next_ts();
        self.store.apply_sparse(CrdtOp::SpawnNode {
            ts,
            node: root_eid,
            parent: None,
        });
        let ts = self.next_ts();
        self.store.apply_sparse(CrdtOp::AttachComponent {
            ts,
            component_id: root_cid,
            owner: root_eid,
            kind: ComponentKind::FormulaRoot,
        });
        let ts = self.next_ts();
        self.store.apply_sparse(CrdtOp::SetComponentProperty {
            ts,
            component_id: root_cid,
            prop_key: edit_field_id::FORMULA_ROOT_SCHEMA_VERSION,
            value: PropValue::U32(FORMULA_ROOT_SCHEMA_VERSION_V1),
        });
        root_eid
    }

    /// Apply Phase A `EditSpawnPrefab` identically to host `prepare_spawn_prefab`
    /// (`ExternalRefPolicy::Clear`), returning `(new_root_eid, entity_remap, component_remap)`.
    fn apply_phase_a(&mut self, spawn: &EditSpawnPrefab) -> Result<SpawnRemapResult, String> {
        let doc = subtree_prefab_from_edit_spawn_prefab(spawn)
            .ok_or_else(|| "subtree_prefab_from_edit_spawn_prefab failed".to_owned())?;
        let mut entity_map = Vec::with_capacity(doc.prefab.nodes.len());
        for node in &doc.prefab.nodes {
            let new_eid = self.next_eid;
            self.next_eid += 1;
            entity_map.push((node.entity_id, new_eid));
            self.positions.insert(new_eid, [0.0, 0.0, 0.0]);
        }
        let mut component_map = Vec::with_capacity(doc.prefab.components.len());
        for comp in &doc.prefab.components {
            let new_cid = self.next_cid;
            self.next_cid += 1;
            component_map.push((comp.component_id, new_cid));
        }
        let parent = (spawn.parent_entity_id != 0).then_some(spawn.parent_entity_id);
        let ts = self.next_ts();
        let plan = remap_subtree_with_fixed_map(
            &doc.prefab,
            Some(parent),
            &entity_map,
            &component_map,
            ExternalRefPolicy::Clear,
            ts,
        )
        .ok_or_else(|| "remap_subtree_with_fixed_map failed".to_owned())?;
        if !apply_duplicate_plan_sparse(&mut self.store, &plan) {
            return Err("apply_duplicate_plan_sparse failed".to_owned());
        }
        Ok((plan.remap.root_entity_id, entity_map, component_map))
    }

    /// Apply Phase B `EditOp` list onto `self.store`.
    fn apply_phase_b(&mut self, ops: &[EditOp]) -> Result<(), String> {
        if ops.len() > MAX_EDIT_BATCH_OPS {
            return Err(format!("batch limit exceeded: {}", ops.len()));
        }
        for edit_op in ops {
            let Some(ref op) = edit_op.op else {
                return Err("empty EditOp".to_owned());
            };
            match op {
                Op::Reparent(r) => {
                    let cur_parent = self.store.parent(r.child_entity_id).unwrap_or(0);
                    if cur_parent != r.expected_parent_entity_id {
                        return Err(format!(
                            "reparent precondition mismatch for {}: expected {}, actual {}",
                            r.child_entity_id, r.expected_parent_entity_id, cur_parent
                        ));
                    }
                    let ts = self.next_ts();
                    let new_parent =
                        (r.new_parent_entity_id != 0).then_some(r.new_parent_entity_id);
                    self.store.apply_sparse(CrdtOp::MoveNode {
                        ts,
                        node: r.child_entity_id,
                        new_parent,
                    });
                }
                Op::SetField(f) => {
                    let spec = lookup_field_spec(f.field_id)
                        .ok_or_else(|| format!("unknown field_id {}", f.field_id))?;
                    let prop = spec
                        .decode_and_validate(&f.value)
                        .ok_or_else(|| format!("decode failed for field_id {}", f.field_id))?;
                    let ts = self.next_ts();
                    if f.component_id > 0 {
                        self.store.apply_sparse(CrdtOp::SetComponentProperty {
                            ts,
                            component_id: f.component_id,
                            prop_key: f.field_id,
                            value: prop,
                        });
                    } else {
                        self.store.apply_sparse(CrdtOp::SetProperty {
                            ts,
                            node: f.entity_id,
                            prop_key: f.field_id,
                            value: prop,
                        });
                    }
                }
                Op::Despawn(d) => {
                    let ts = self.next_ts();
                    self.store.apply_sparse(CrdtOp::MoveNode {
                        ts,
                        node: d.entity_id,
                        new_parent: Some(TRASH_ENTITY_ID),
                    });
                    self.positions.remove(&d.entity_id);
                }
                other => return Err(format!("unexpected Phase B op: {other:?}")),
            }
        }
        Ok(())
    }

    fn apply_text(&mut self, root_eid: EntityId, text: &str) -> Result<(), String> {
        let plan = plan_formula_text_diff(&self.store, root_eid, text)
            .map_err(|e| format!("plan failed: {e}"))?;
        let (entity_remap, component_remap) = if let Some(ref spawn) = plan.phase_a_spawn {
            let (_new_root, er, cr) = self.apply_phase_a(spawn)?;
            (er, cr)
        } else {
            (Vec::new(), Vec::new())
        };
        if plan.phase_b_op_count() > 0 {
            let ops = plan
                .resolve_phase_b_ops(&entity_remap, &component_remap)
                .map_err(|e| format!("resolve failed: {e}"))?;
            self.apply_phase_b(&ops)?;
        }
        Ok(())
    }
}

#[test]
fn roundtrip_new_graph_then_existing_only_update_preserves_ids_and_positions() -> Result<(), String>
{
    let mut app = TestApplier::new();
    let root_eid = app.spawn_formula_root();

    let initial_dsl = "\
bind slider_val = comp(1042).SLIDER_VALUE;
var gain: f32 = 2.0;
let scaled: f32 = slider_val * gain;
drive comp(2010).LIGHT_COLOR_RGBA.w = scaled;
";
    app.apply_text(root_eid, initial_dsl)?;

    // Record existing entity/component IDs and assign custom Unpacked 3D coordinates.
    let before = extract_formula_root_graph(&app.store, root_eid)
        .ok_or_else(|| "missing root graph after initial apply".to_owned())?;
    let mut saved_ids: BTreeMap<String, (EntityId, ComponentId)> = BTreeMap::new();
    for (idx, node) in before.nodes.iter().enumerate() {
        let pos = [idx as f64 * 1.5, 2.0, -3.0];
        app.positions.insert(node.owner_entity_id, pos);
        if !node.name.is_empty() {
            saved_ids.insert(node.name.clone(), (node.owner_entity_id, node.component_id));
        }
    }

    // Reformat and verify AST equivalence.
    let formatted_before = format_formula_root_dsl(&app.store, root_eid)
        .ok_or_else(|| "format_formula_root_dsl failed".to_owned())?;
    let expected_ast = parse_formula_dsl(initial_dsl).map_err(|e| e.to_string())?;
    let roundtripped_ast = parse_formula_dsl(&formatted_before).map_err(|e| e.to_string())?;
    assert_eq!(roundtripped_ast, expected_ast);

    // Existing-only edit: change `gain` constant from 2.0 to 4.5 (zero Phase A spawns).
    let updated_dsl = "\
bind slider_val = comp(1042).SLIDER_VALUE;
var gain: f32 = 4.5;
let scaled: f32 = slider_val * gain;
drive comp(2010).LIGHT_COLOR_RGBA.w = scaled;
";
    let plan =
        plan_formula_text_diff(&app.store, root_eid, updated_dsl).map_err(|e| e.to_string())?;
    assert!(
        plan.phase_a_spawn.is_none(),
        "existing-only edit must not emit Phase A EditSpawnPrefab"
    );
    assert_eq!(plan.added_count, 0);
    assert_eq!(plan.removed_count, 0);
    assert_eq!(
        plan.phase_b_op_count(),
        1,
        "only the single changed CONST_F32X4 field should be updated"
    );
    let ops = plan
        .resolve_phase_b_ops(&[], &[])
        .map_err(|e| e.to_string())?;
    app.apply_phase_b(&ops)?;

    // Verify all existing EntityIds, ComponentIds, and 3D positions were preserved.
    let after = extract_formula_root_graph(&app.store, root_eid)
        .ok_or_else(|| "missing root graph after update".to_owned())?;
    for (idx, node) in after.nodes.iter().enumerate() {
        if let Some(&(orig_eid, orig_cid)) = saved_ids.get(&node.name) {
            assert_eq!(node.owner_entity_id, orig_eid);
            assert_eq!(node.component_id, orig_cid);
        }
        assert_eq!(
            app.positions.get(&node.owner_entity_id),
            Some(&[idx as f64 * 1.5, 2.0, -3.0])
        );
    }

    let formatted_after = format_formula_root_dsl(&app.store, root_eid)
        .ok_or_else(|| "format after update failed".to_owned())?;
    assert_eq!(
        parse_formula_dsl(&formatted_after).map_err(|e| e.to_string())?,
        parse_formula_dsl(updated_dsl).map_err(|e| e.to_string())?
    );
    Ok(())
}

#[test]
fn mixed_add_update_remove_and_impulse_toggle_roundtrip() -> Result<(), String> {
    let mut app = TestApplier::new();
    let root_eid = app.spawn_formula_root();

    let v1 = "\
var door_open: bool = false;
var unused_flag: bool = true;
";
    app.apply_text(root_eid, v1)?;
    let before = extract_formula_root_graph(&app.store, root_eid)
        .ok_or_else(|| "missing v1 graph".to_owned())?;
    let door_before = before
        .nodes
        .iter()
        .find(|n| n.name == "door_open")
        .ok_or_else(|| "missing door_open".to_owned())?;
    let door_eid = door_before.owner_entity_id;
    let door_cid = door_before.component_id;
    app.positions.insert(door_eid, [7.0, 8.0, 9.0]);

    // v2 keeps `door_open`, removes `unused_flag`, and adds Impulse toggle + SetNodeActive.
    let v2 = "\
var door_open: bool = false;
let toggled: bool = !door_open;
on button(comp(1050)) {
    door_open = toggled;
    set entity(3001).NODE_ACTIVE = door_open;
}
";
    let plan = plan_formula_text_diff(&app.store, root_eid, v2).map_err(|e| e.to_string())?;
    assert!(plan.phase_a_spawn.is_some());
    assert_eq!(plan.matched_count, 1);
    assert_eq!(plan.removed_count, 1);
    assert!(plan.added_count >= 4);

    app.apply_text(root_eid, v2)?;

    let after = extract_formula_root_graph(&app.store, root_eid)
        .ok_or_else(|| "missing v2 graph".to_owned())?;
    let door_after = after
        .nodes
        .iter()
        .find(|n| n.name == "door_open")
        .ok_or_else(|| "missing door_open after v2".to_owned())?;
    assert_eq!(door_after.owner_entity_id, door_eid);
    assert_eq!(door_after.component_id, door_cid);
    assert_eq!(app.positions.get(&door_eid), Some(&[7.0, 8.0, 9.0]));

    let formatted = format_formula_dsl(&after);
    assert_eq!(
        parse_formula_dsl(&formatted).map_err(|e| e.to_string())?,
        parse_formula_dsl(v2).map_err(|e| e.to_string())?
    );
    Ok(())
}

#[test]
fn create_new_root_pure_graph_is_single_phase_a_atomic() -> Result<(), String> {
    let mut app = TestApplier::new();
    let dsl = "\
var a: f32 = 1.0;
var b: f32 = 2.0;
let sum: f32 = a + b;
";
    let desired = parse_formula_dsl(dsl).map_err(|e| e.to_string())?;
    let plan = plan_formula_create_new_root(0, "MyFormula", &desired).map_err(|e| e.to_string())?;
    assert!(plan.phase_a_spawn.is_some());
    assert_eq!(
        plan.phase_b_op_count(),
        0,
        "pure internal new-root graph requires zero Phase B ops (1 scene_rev atomic)"
    );

    let Some(ref spawn) = plan.phase_a_spawn else {
        return Err("missing phase_a_spawn".to_owned());
    };
    let (new_root_eid, _er, _cr) = app.apply_phase_a(spawn)?;
    let formatted = format_formula_root_dsl(&app.store, new_root_eid)
        .ok_or_else(|| "format new root failed".to_owned())?;
    assert_eq!(
        parse_formula_dsl(&formatted).map_err(|e| e.to_string())?,
        desired
    );
    Ok(())
}

#[test]
fn duplicate_and_unnamed_nodes_tie_break_deterministically_by_component_id() -> Result<(), String> {
    let mut app = TestApplier::new();
    let root_eid = app.spawn_formula_root();

    // Manually seed two child Slots with duplicate NODE_NAME "dup" (cid 1001 < cid 1002).
    let mut seed_var = |name: &str, val: f32| -> (EntityId, ComponentId) {
        let eid = app.next_eid;
        app.next_eid += 1;
        let cid = app.next_cid;
        app.next_cid += 1;
        let ts = app.next_ts();
        app.store.apply_sparse(CrdtOp::SpawnNode {
            ts,
            node: eid,
            parent: Some(root_eid),
        });
        let ts = app.next_ts();
        app.store.apply_sparse(CrdtOp::SetProperty {
            ts,
            node: eid,
            prop_key: edit_field_id::NODE_NAME,
            value: PropValue::Bytes(name.as_bytes().to_vec()),
        });
        let ts = app.next_ts();
        app.store.apply_sparse(CrdtOp::AttachComponent {
            ts,
            component_id: cid,
            owner: eid,
            kind: ComponentKind::FormulaNode,
        });
        for (k, v) in [
            (
                edit_field_id::FORMULA_NODE_OP,
                PropValue::U32(FormulaOp::StateVar as u32),
            ),
            (
                edit_field_id::FORMULA_NODE_VALUE_TYPE,
                PropValue::U32(FormulaValueType::F32 as u32),
            ),
            (
                edit_field_id::FORMULA_NODE_CONST_F32X4,
                PropValue::F32x4([val, 0.0, 0.0, 0.0]),
            ),
        ] {
            let ts = app.next_ts();
            app.store.apply_sparse(CrdtOp::SetComponentProperty {
                ts,
                component_id: cid,
                prop_key: k,
                value: v,
            });
        }
        (eid, cid)
    };

    let (eid_low, cid_low) = seed_var("dup", 1.0);
    let (_eid_high, _cid_high) = seed_var("dup", 2.0);

    // Desired graph keeps only one `var dup: f32 = 3.0;`: lowest ComponentId must be preserved.
    app.apply_text(root_eid, "var dup: f32 = 3.0;\n")?;
    let after = extract_formula_root_graph(&app.store, root_eid)
        .ok_or_else(|| "missing graph after dedup".to_owned())?;
    assert_eq!(after.nodes.len(), 1);
    assert_eq!(after.nodes[0].owner_entity_id, eid_low);
    assert_eq!(after.nodes[0].component_id, cid_low);
    Ok(())
}

#[test]
fn fail_closed_on_syntax_type_error_missing_root_and_batch_limit() -> Result<(), String> {
    let mut app = TestApplier::new();
    let root_eid = app.spawn_formula_root();

    // Missing FormulaRoot -> RootNotFound
    let empty_ast = parse_formula_dsl("").map_err(|e| e.to_string())?;
    assert!(matches!(
        plan_formula_diff_for_existing_root(&app.store, 9999, &empty_ast),
        Err(FormulaDiffError::RootNotFound { entity_id: 9999 })
    ));

    // Syntax error -> Parse error with span
    assert!(matches!(
        plan_formula_text_diff(&app.store, root_eid, "var x: f32 = ;"),
        Err(FormulaDiffError::Parse(_))
    ));

    // Type mismatch -> Parse(TypeMismatch)
    let ty_err = plan_formula_text_diff(&app.store, root_eid, "var x: bool = 1.5;");
    assert!(matches!(
        ty_err,
        Err(FormulaDiffError::Parse(e)) if matches!(e.kind, FormulaDslErrorKind::TypeMismatch { .. })
    ));

    // Exceeding MAX_EDIT_BATCH_OPS (32): adding 34 new nodes to an existing root requires 33 Reparents (> 32).
    let mut big_dsl = String::new();
    for i in 0..34 {
        big_dsl.push_str(&format!("var v{i}: f32 = {i}.0;\n"));
    }
    let err = plan_formula_text_diff(&app.store, root_eid, &big_dsl);
    assert!(matches!(
        err,
        Err(FormulaDiffError::BatchLimitExceeded {
            op_count,
            max: MAX_EDIT_BATCH_OPS
        }) if op_count > MAX_EDIT_BATCH_OPS
    ));

    // Invalid Phase A remap fails closed.
    let plan = plan_formula_text_diff(
        &app.store,
        root_eid,
        "var a: f32 = 1.0;\nvar b: f32 = 2.0;\n",
    )
    .map_err(|e| e.to_string())?;
    assert!(matches!(
        plan.resolve_phase_b_ops(&[], &[]),
        Err(FormulaDiffError::InvalidRemap { .. })
    ));
    Ok(())
}
