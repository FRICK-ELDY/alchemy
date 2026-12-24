//! Integration tests for Shader text DSL ⇄ `ShaderRoot` child-Slot AST Diff Apply (s-1051).

use std::collections::BTreeMap;

use alchemy_protocol::edit_op::Op;
use alchemy_protocol::{edit_field_id, EditOp, EditSpawnPrefab, MAX_EDIT_BATCH_OPS};
use alchemy_shared_sim::{
    apply_duplicate_plan_sparse, builtin_liltoon_dsl, builtin_pbs_dsl, emit_wgsl,
    extract_shader_root_graph, format_shader_dsl, format_shader_root_dsl, lookup_field_spec,
    parse_shader_dsl, plan_shader_create_new_root, plan_shader_text_diff,
    remap_subtree_with_fixed_map, subtree_prefab_from_edit_spawn_prefab, ComponentId,
    ComponentKind, CrdtOp, EntityId, ExternalRefPolicy, OpTimestamp, PropValue, SceneStore,
    ShaderMode, ShaderOp, ShaderValueType, SHADER_ROOT_SCHEMA_VERSION_V1, TRASH_ENTITY_ID,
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

    fn set_comp_prop(&mut self, cid: ComponentId, prop_key: u32, value: PropValue) {
        let ts = self.next_ts();
        self.store.apply_sparse(CrdtOp::SetComponentProperty {
            ts,
            component_id: cid,
            prop_key,
            value,
        });
    }

    fn spawn_shader_root(&mut self, mode: ShaderMode) -> EntityId {
        let (root_eid, root_cid) = (self.next_eid, self.next_cid);
        self.next_eid += 1;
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
            kind: ComponentKind::ShaderRoot,
        });
        self.set_comp_prop(
            root_cid,
            edit_field_id::SHADER_ROOT_MODE,
            PropValue::U32(mode as u32),
        );
        self.set_comp_prop(
            root_cid,
            edit_field_id::SHADER_ROOT_SCHEMA_VERSION,
            PropValue::U32(SHADER_ROOT_SCHEMA_VERSION_V1),
        );
        root_eid
    }

    fn spawn_named_param(
        &mut self,
        parent: EntityId,
        eid: EntityId,
        cid: ComponentId,
        name: &[u8],
        val: f32,
    ) {
        let ts = self.next_ts();
        self.store.apply_sparse(CrdtOp::SpawnNode {
            ts,
            node: eid,
            parent: Some(parent),
        });
        let ts = self.next_ts();
        self.store.apply_sparse(CrdtOp::SetProperty {
            ts,
            node: eid,
            prop_key: edit_field_id::NODE_NAME,
            value: PropValue::Bytes(name.to_vec()),
        });
        let ts = self.next_ts();
        self.store.apply_sparse(CrdtOp::AttachComponent {
            ts,
            component_id: cid,
            owner: eid,
            kind: ComponentKind::ShaderNode,
        });
        self.set_comp_prop(
            cid,
            edit_field_id::SHADER_NODE_OP,
            PropValue::U32(ShaderOp::ParamFloat as u32),
        );
        self.set_comp_prop(
            cid,
            edit_field_id::SHADER_NODE_VALUE_TYPE,
            PropValue::U32(ShaderValueType::Float as u32),
        );
        self.set_comp_prop(
            cid,
            edit_field_id::SHADER_NODE_CONST_F32X4,
            PropValue::F32x4([val, 0.0, 0.0, 0.0]),
        );
    }

    fn apply_phase_a(&mut self, spawn: &EditSpawnPrefab) -> Result<SpawnRemapResult, String> {
        let doc = subtree_prefab_from_edit_spawn_prefab(spawn)
            .ok_or("subtree_prefab_from_edit_spawn_prefab failed")?;
        let entity_map: Vec<_> = doc
            .prefab
            .nodes
            .iter()
            .map(|n| {
                let id = self.next_eid;
                self.next_eid += 1;
                self.positions.insert(id, [0.0; 3]);
                (n.entity_id, id)
            })
            .collect();
        let component_map: Vec<_> = doc
            .prefab
            .components
            .iter()
            .map(|c| {
                let id = self.next_cid;
                self.next_cid += 1;
                (c.component_id, id)
            })
            .collect();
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
        .ok_or("remap_subtree_with_fixed_map failed")?;
        apply_duplicate_plan_sparse(&mut self.store, &plan);
        let new_root_eid = entity_map
            .iter()
            .find(|&&(old, _)| old == spawn.root_local_entity_id)
            .map(|&(_, new)| new)
            .ok_or("missing root entity remap")?;
        Ok((new_root_eid, entity_map, component_map))
    }

    fn apply_phase_b(&mut self, ops: &[EditOp]) -> Result<(), String> {
        if ops.len() > MAX_EDIT_BATCH_OPS {
            return Err(format!("batch exceeds MAX_EDIT_BATCH_OPS: {}", ops.len()));
        }
        for edit_op in ops {
            let Some(ref op) = edit_op.op else {
                return Err("empty EditOp".to_owned());
            };
            match op {
                Op::SetField(f) => {
                    let spec = lookup_field_spec(f.field_id)
                        .ok_or_else(|| format!("unknown field_id {}", f.field_id))?;
                    let prop = spec
                        .decode_and_validate(&f.value)
                        .ok_or_else(|| format!("decode failed for field_id {}", f.field_id))?;
                    if f.component_id == 0 {
                        let ts = self.next_ts();
                        self.store.apply_sparse(CrdtOp::SetProperty {
                            ts,
                            node: f.entity_id,
                            prop_key: f.field_id,
                            value: prop,
                        });
                    } else {
                        self.set_comp_prop(f.component_id, f.field_id, prop);
                    }
                }
                Op::Reparent(r) => {
                    let cur_parent = self.store.parent(r.child_entity_id).unwrap_or(0);
                    if cur_parent != r.expected_parent_entity_id {
                        return Err(format!(
                            "reparent mismatch for {}: expected {}, actual {}",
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
                Op::SetComponentEnabled(e) => {
                    let ts = self.next_ts();
                    self.store.apply_sparse(CrdtOp::SetComponentEnabled {
                        ts,
                        component_id: e.component_id,
                        enabled: e.enabled,
                    });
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
                other => return Err(format!("unexpected EditOp in Phase B: {other:?}")),
            }
        }
        Ok(())
    }

    fn apply_plan(
        &mut self,
        plan: &alchemy_shared_sim::ShaderDiffPlan,
    ) -> Result<EntityId, String> {
        let (root_eid, er, cr) = if let Some(ref sp) = plan.phase_a_spawn {
            let (new_root, er, cr) = self.apply_phase_a(sp)?;
            (plan.root_entity_id.unwrap_or(new_root), er, cr)
        } else {
            (
                plan.root_entity_id.ok_or("missing root_entity_id")?,
                vec![],
                vec![],
            )
        };
        if plan.phase_b_op_count() > 0 {
            let ops = plan
                .resolve_phase_b_ops(&er, &cr)
                .map_err(|e| e.to_string())?;
            self.apply_phase_b(&ops)?;
        }
        Ok(root_eid)
    }

    fn apply_dsl(
        &mut self,
        root_eid: EntityId,
        dsl: &str,
    ) -> Result<alchemy_shared_sim::ShaderDiffPlan, String> {
        let plan = plan_shader_text_diff(&self.store, root_eid, dsl).map_err(|e| e.to_string())?;
        self.apply_plan(&plan)?;
        Ok(plan)
    }
}

#[test]
fn existing_only_updates_use_single_batch_and_preserve_ids_and_3d_positions() -> Result<(), String>
{
    let mut app = TestApplier::new();
    let root_eid = app.spawn_shader_root(ShaderMode::DualAst);

    let dsl_v1 = "param base_color: color = color(1.0, 0.5, 0.25, 1.0);\n\
                  param emission_scale: float = 0.2 range(0.0, 2.0);\n\
                  let em: color = base_color * emission_scale;\n\
                  surface { albedo: base_color, emission: em, }\n";
    let plan1 = app.apply_dsl(root_eid, dsl_v1)?;
    assert!(plan1.phase_a_spawn.is_some() && plan1.added_count == 4);

    let g1 = extract_shader_root_graph(&app.store, root_eid).ok_or("extract g1 failed")?;
    assert!(g1.is_valid());
    let mut saved_ids: BTreeMap<String, (EntityId, ComponentId)> = BTreeMap::new();
    for (idx, n) in g1.nodes.iter().enumerate() {
        app.positions
            .insert(n.owner_entity_id, [(idx as f64) * 1.5, 2.0, -0.5]);
        if !n.name.is_empty() {
            saved_ids.insert(n.name.clone(), (n.owner_entity_id, n.component_id));
        }
    }

    let formatted1 = format_shader_root_dsl(&app.store, root_eid).ok_or("format1 failed")?;
    assert!(plan_shader_text_diff(&app.store, root_eid, &formatted1)
        .map_err(|e| e.to_string())?
        .is_noop());

    let dsl_v2 = "param base_color: color = color(0.2, 0.8, 0.9, 1.0);\n\
                  param emission_scale: float = 0.75 range(0.0, 4.0);\n\
                  let em: color = base_color * emission_scale;\n\
                  surface { albedo: base_color, emission: em, }\n";
    let plan2 = app.apply_dsl(root_eid, dsl_v2)?;
    assert!(plan2.phase_a_spawn.is_none() && plan2.phase_b_op_count() > 0);
    assert_eq!(
        (plan2.matched_count, plan2.added_count, plan2.removed_count),
        (4, 0, 0)
    );

    let g2 = extract_shader_root_graph(&app.store, root_eid).ok_or("extract g2 failed")?;
    assert!(g2.is_valid());
    for (name, &(old_eid, old_cid)) in &saved_ids {
        let found = g2
            .nodes
            .iter()
            .find(|n| n.name == *name)
            .ok_or_else(|| format!("missing {name}"))?;
        assert_eq!(
            (found.owner_entity_id, found.component_id),
            (old_eid, old_cid)
        );
        assert!(app.positions.contains_key(&old_eid));
    }
    let wgsl = emit_wgsl(&g2).map_err(|e| format!("emit_wgsl failed: {e:?}"))?;
    assert!(wgsl.wgsl.contains("fn fs_main"));
    Ok(())
}

#[test]
fn mixed_add_update_delete_preserves_matched_nodes_and_switches_root_mode() -> Result<(), String> {
    let mut app = TestApplier::new();
    let root_eid = app.spawn_shader_root(ShaderMode::Pbs);

    let dsl_v1 = "param base_color: color = color(1.0, 1.0, 1.0, 1.0);\n\
                  param old_factor: float = 0.5 range(0.0, 1.0);\n\
                  let tinted: color = base_color * old_factor;\n\
                  surface { albedo: tinted, }\n";
    app.apply_dsl(root_eid, dsl_v1)?;
    let g1 = extract_shader_root_graph(&app.store, root_eid).ok_or("extract g1 failed")?;
    assert_eq!(g1.root.mode, ShaderMode::DualAst);
    let base_ids = g1
        .nodes
        .iter()
        .find(|n| n.name == "base_color")
        .map(|n| (n.owner_entity_id, n.component_id))
        .ok_or("missing base_color")?;

    let dsl_v2 = "param base_color: color = color(0.9, 0.9, 1.0, 1.0);\n\
                  param rim_color: color = color(1.0, 0.8, 0.5, 1.0);\n\
                  let rim: color = rim_light(rim_color);\n\
                  let sum: color = base_color + rim;\n\
                  surface { albedo: sum, }\n";
    let plan2 = plan_shader_text_diff(&app.store, root_eid, dsl_v2).map_err(|e| e.to_string())?;
    assert!(plan2.phase_a_spawn.is_some() && plan2.added_count > 0 && plan2.removed_count > 0);
    app.apply_plan(&plan2)?;

    let g2 = extract_shader_root_graph(&app.store, root_eid)
        .ok_or_else(|| "extract g2 failed".to_owned())?;
    assert!(g2.is_valid());
    let base_after = g2
        .nodes
        .iter()
        .find(|n| n.name == "base_color")
        .map(|n| (n.owner_entity_id, n.component_id))
        .ok_or_else(|| "missing base_color after mixed edit".to_owned())?;
    assert_eq!(base_after, base_ids);
    assert!(g2.nodes.iter().all(|n| n.name != "old_factor"));
    assert_eq!(
        parse_shader_dsl(&format_shader_dsl(&g2)).map_err(|e| e.to_string())?,
        parse_shader_dsl(dsl_v2).map_err(|e| e.to_string())?
    );
    Ok(())
}

#[test]
fn create_new_shader_root_from_builtin_liltoon_and_pbs_roundtrips_to_wgsl() -> Result<(), String> {
    for (idx, (name, tpl)) in [
        ("StandardLilToon", builtin_liltoon_dsl()),
        ("StandardPbs", builtin_pbs_dsl()),
    ]
    .into_iter()
    .enumerate()
    {
        let mut app = TestApplier::new();
        let desired = parse_shader_dsl(tpl).map_err(|e| format!("parse {name}: {e}"))?;
        let plan = plan_shader_create_new_root(0, name, &desired)
            .map_err(|e| format!("plan {name}: {e}"))?;
        assert!(plan.phase_a_spawn.is_some() && plan.phase_b_op_count() == 0);
        let root_eid = app.apply_plan(&plan)?;
        let extracted = extract_shader_root_graph(&app.store, root_eid).ok_or("extract failed")?;
        assert!(extracted.is_valid() && extracted.root.mode == ShaderMode::DualAst);
        assert_eq!(format_shader_dsl(&extracted), tpl);
        let wgsl = emit_wgsl(&extracted).map_err(|e| format!("emit_wgsl {idx}: {e:?}"))?;
        assert!(wgsl.wgsl.contains("fn vs_main") && wgsl.wgsl.contains("fn fs_main"));

        let existing_root = app.spawn_shader_root(ShaderMode::Pbs);
        let existing_plan = app.apply_dsl(existing_root, tpl)?;
        assert!(existing_plan.phase_b_op_count() <= MAX_EDIT_BATCH_OPS);
        assert_eq!(
            format_shader_root_dsl(&app.store, existing_root).as_deref(),
            Some(tpl)
        );
    }
    Ok(())
}

#[test]
fn external_texture_ref_survives_phase_a_clear_via_phase_b() -> Result<(), String> {
    let mut app = TestApplier::new();
    let root_eid = app.spawn_shader_root(ShaderMode::DualAst);
    let dsl_v1 = "tex main_tex = comp(777);\nlet uv: vec2 = uv0();\n\
                  let c: color = sample_tex2d(main_tex, uv);\nsurface { albedo: c, }\n";
    app.apply_dsl(root_eid, dsl_v1)?;
    let g1 = extract_shader_root_graph(&app.store, root_eid).ok_or("extract g1 failed")?;
    let tex1 = g1
        .nodes
        .iter()
        .find(|n| n.op == ShaderOp::ParamTexture && n.name == "main_tex")
        .ok_or("missing main_tex")?;
    assert_eq!(tex1.texture_ref, 777);
    let tex_cid = tex1.component_id;

    let plan2 = app.apply_dsl(root_eid, &dsl_v1.replace("777", "888"))?;
    assert!(plan2.phase_a_spawn.is_none() && plan2.phase_b_op_count() == 1);
    let g2 = extract_shader_root_graph(&app.store, root_eid).ok_or("extract g2 failed")?;
    let tex2 = g2
        .nodes
        .iter()
        .find(|n| n.op == ShaderOp::ParamTexture && n.name == "main_tex")
        .ok_or("missing main_tex v2")?;
    assert_eq!((tex2.texture_ref, tex2.component_id), (888, tex_cid));
    Ok(())
}

#[test]
fn duplicate_node_names_tiebreak_by_component_id_ascending() -> Result<(), String> {
    let mut app = TestApplier::new();
    let root_eid = app.spawn_shader_root(ShaderMode::DualAst);
    for (eid, cid, val) in [(201u32, 1500u64, 0.25f32), (202, 1600, 0.75)] {
        app.spawn_named_param(root_eid, eid, cid, b"dup", val);
    }
    let dsl = "param dup: float = 0.5 range(0.0, 1.0);\n\
               let col: color = color(dup, dup, dup, 1.0);\nsurface { albedo: col, }\n";
    app.apply_dsl(root_eid, dsl)?;
    let g = extract_shader_root_graph(&app.store, root_eid).ok_or("extract dup failed")?;
    let kept = g
        .nodes
        .iter()
        .find(|n| n.name == "dup")
        .ok_or("missing dup")?;
    assert_eq!((kept.component_id, kept.owner_entity_id), (1500, 201));
    Ok(())
}

#[test]
fn disabled_existing_node_is_reenabled_in_phase_b_and_emits_valid_wgsl() -> Result<(), String> {
    let mut app = TestApplier::new();
    let root_eid = app.spawn_shader_root(ShaderMode::DualAst);
    let dsl =
        "param base_color: color = color(1.0, 0.5, 0.25, 1.0);\nsurface { albedo: base_color, }\n";
    app.apply_dsl(root_eid, dsl)?;
    let g1 = extract_shader_root_graph(&app.store, root_eid).ok_or("extract g1 failed")?;
    let base_cid = g1
        .nodes
        .iter()
        .find(|n| n.name == "base_color")
        .ok_or("missing base_color")?
        .component_id;
    let ts = app.next_ts();
    app.store.apply_sparse(CrdtOp::SetComponentEnabled {
        ts,
        component_id: base_cid,
        enabled: false,
    });

    let plan = app.apply_dsl(root_eid, dsl)?;
    assert!(plan.phase_a_spawn.is_none() && plan.phase_b_op_count() == 1);
    let g2 = extract_shader_root_graph(&app.store, root_eid).ok_or("extract g2 failed")?;
    assert!(
        g2.is_valid()
            && g2
                .nodes
                .iter()
                .any(|n| n.component_id == base_cid && n.enabled)
    );
    assert!(emit_wgsl(&g2).is_ok());
    Ok(())
}
