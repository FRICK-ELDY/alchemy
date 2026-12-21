//! Target effect emission (`emit_target_effects`) with registry validation and tick budget cap.

use std::collections::BTreeMap;

use alchemy_protocol::{edit_field_id, known_field_id};

use super::super::ast::{LogicGraphNode, LogicNodeKind, LogicTargetOp};
use super::effects::{
    LogicEffect, Ring1DiscreteEffect, VolatileRing2Effect, MAX_LOGIC_EFFECTS_PER_TICK,
};
use super::formula_impulse::push_ring1_rate_limited;
use crate::scene_store::{
    ComponentKind, FieldValueKind, PropValue, SceneStore, ALL_COMPONENT_SPECS, LOGIC_SCALAR_MAX,
    LOGIC_VALUE_B_MAX,
};

#[inline]
pub(super) fn has_target(node: &LogicGraphNode) -> bool {
    node.target_component != 0 || node.target_entity != 0
}

pub(super) fn emit_target_effects(
    store: &SceneStore,
    node: &LogicGraphNode,
    output: f32,
    out: &mut Vec<LogicEffect>,
) {
    if out.len() >= MAX_LOGIC_EFFECTS_PER_TICK {
        return;
    }
    let active = output > 0.5;
    match node.target_op {
        LogicTargetOp::ToggleLight => {
            if node.target_component != 0 {
                if let Some(comp) = store.component(node.target_component) {
                    if comp.attached
                        && store.is_live(comp.owner)
                        && comp.kind == ComponentKind::Light
                    {
                        out.push(LogicEffect::SetComponentEnabled {
                            component_id: comp.id,
                            enabled: active,
                        });
                    }
                }
            } else if node.target_entity != 0 && store.is_live(node.target_entity) {
                for comp in store.entity_components(node.target_entity) {
                    if out.len() >= MAX_LOGIC_EFFECTS_PER_TICK {
                        break;
                    }
                    if comp.kind == ComponentKind::Light {
                        out.push(LogicEffect::SetComponentEnabled {
                            component_id: comp.id,
                            enabled: active,
                        });
                    }
                }
            }
        }
        LogicTargetOp::SetLightIntensity => {
            let intensity = if active {
                node.value_b.clamp(0.0, LOGIC_SCALAR_MAX)
            } else {
                0.0
            };
            let push_light = |comp: &crate::scene_store::ComponentRecord,
                              effects: &mut Vec<LogicEffect>| {
                if effects.len() >= MAX_LOGIC_EFFECTS_PER_TICK || comp.kind != ComponentKind::Light
                {
                    return;
                }
                let mut rgba = match comp.property(edit_field_id::LIGHT_COLOR_RGBA) {
                    Some(PropValue::F32x4(c)) => *c,
                    _ => [1.0, 1.0, 1.0, 1.0],
                };
                rgba[3] = intensity;
                effects.push(LogicEffect::SetComponentProp {
                    component_id: comp.id,
                    field_id: edit_field_id::LIGHT_COLOR_RGBA,
                    value: PropValue::F32x4(rgba),
                });
            };
            if node.target_component != 0 {
                if let Some(comp) = store.component(node.target_component) {
                    if comp.attached && store.is_live(comp.owner) {
                        push_light(comp, out);
                    }
                }
            } else if node.target_entity != 0 && store.is_live(node.target_entity) {
                for comp in store.entity_components(node.target_entity) {
                    push_light(comp, out);
                }
            }
        }
        LogicTargetOp::SetEmissive => {
            let level = if active {
                node.value_b.clamp(0.0, LOGIC_SCALAR_MAX)
            } else {
                0.0
            };
            let push_mat = |comp: &crate::scene_store::ComponentRecord,
                            effects: &mut Vec<LogicEffect>| {
                if effects.len() >= MAX_LOGIC_EFFECTS_PER_TICK
                    || comp.kind != ComponentKind::Material
                {
                    return;
                }
                effects.push(LogicEffect::SetComponentProp {
                    component_id: comp.id,
                    field_id: edit_field_id::MATERIAL_EMISSIVE_RGBA,
                    value: PropValue::F32x4([level, level, level, 0.0]),
                });
            };
            if node.target_component != 0 {
                if let Some(comp) = store.component(node.target_component) {
                    if comp.attached && store.is_live(comp.owner) {
                        push_mat(comp, out);
                    }
                }
            } else if node.target_entity != 0 && store.is_live(node.target_entity) {
                for comp in store.entity_components(node.target_entity) {
                    push_mat(comp, out);
                }
            }
        }
        LogicTargetOp::MoveDoorY => {
            let target_e = if node.target_entity != 0 {
                node.target_entity
            } else {
                node.owner_entity_id
            };
            if target_e != 0 && store.is_live(target_e) {
                let dy = if active {
                    node.value_b.clamp(-50.0, 50.0)
                } else {
                    0.0
                };
                out.push(LogicEffect::SetEntityTransformDelta {
                    entity_id: target_e,
                    delta_pos_y: Some(dy),
                    delta_yaw_rad: None,
                });
            }
        }
        LogicTargetOp::RotateDoorYaw => {
            let target_e = if node.target_entity != 0 {
                node.target_entity
            } else {
                node.owner_entity_id
            };
            if target_e != 0 && store.is_live(target_e) {
                let yaw = if active {
                    node.value_b.clamp(-360.0, 360.0).to_radians()
                } else {
                    0.0
                };
                out.push(LogicEffect::SetEntityTransformDelta {
                    entity_id: target_e,
                    delta_pos_y: None,
                    delta_yaw_rad: Some(yaw),
                });
            }
        }
        LogicTargetOp::SetNodeActive => {
            if node.target_entity != 0 && store.is_live(node.target_entity) {
                out.push(LogicEffect::SetNodeActive {
                    entity_id: node.target_entity,
                    active,
                });
            }
        }
        LogicTargetOp::ToggleVariable => {}
        LogicTargetOp::SetComponentFieldF32 => {
            // Target field ID is encoded in `value_b` as an exact non-negative integer within
            // `0..=LOGIC_VALUE_B_MAX` (covers component `k * 100` bands such as `1700..=1799`
            // while remaining exact in `f32`; s-789).
            // Fail closed on:
            // - non-Driver source node (prevents `value_b` operand/field-id collision with Math/Branch)
            // - missing/detached/dead target or `ComponentRole::Logic` target (`Logic` / `FormulaRoot` /
            //   `FormulaNode`; prevents self/cross-logic rewrites bypassing graph cycle detection)
            // - non-integer / out-of-range / unknown protocol field id, unregistered field on that
            //   ComponentKind, non-F32 field (e.g. `U32Enum`), or domain validation failure (S28 / s-789).
            if node.kind != LogicNodeKind::Driver
                || node.target_component == 0
                || !output.is_finite()
                || !node.value_b.is_finite()
                || node.value_b < 0.0
                || node.value_b > LOGIC_VALUE_B_MAX
                || node.value_b.fract() != 0.0
            {
                return;
            }
            let field_id = node.value_b as u32;
            if !known_field_id(field_id) {
                return;
            }
            let Some(comp) = store.component(node.target_component) else {
                return;
            };
            if !comp.attached
                || !store.is_live(comp.owner)
                || comp.kind.role() == crate::scene_store::ComponentRole::Logic
            {
                return;
            }
            let Some(spec) = ALL_COMPONENT_SPECS
                .iter()
                .find(|c| c.kind == comp.kind)
                .and_then(|c| c.field(field_id))
            else {
                return;
            };
            if !matches!(
                spec.kind,
                FieldValueKind::F32Range { .. } | FieldValueKind::F32Positive
            ) {
                return;
            }
            let prop = PropValue::F32(output);
            if !(spec.validate)(&prop) {
                return;
            }
            out.push(LogicEffect::SetComponentProp {
                component_id: comp.id,
                field_id,
                value: prop,
            });
        }
    }
}

/// Route legacy `ComponentKind::Logic` [`LogicEffect`]s into Ring 1 (rate-limited) or Ring 2 (volatile).
pub(super) fn route_legacy_split_effects(
    effects: &[LogicEffect],
    sources: &[(LogicNodeKind, crate::scene_store::EntityId)],
    rate_budget: &mut BTreeMap<(crate::scene_store::EntityId, u8, u64), (f64, u32)>,
    ring1_out: &mut Vec<Ring1DiscreteEffect>,
    ring1_sources_out: &mut Vec<crate::scene_store::EntityId>,
    ring2_out: &mut Vec<VolatileRing2Effect>,
    now: f64,
) {
    for (eff, &(src_kind, src_entity_id)) in effects.iter().zip(sources.iter()) {
        match eff {
            LogicEffect::SetEntityTransformDelta {
                entity_id,
                delta_pos_y,
                delta_yaw_rad,
            } => {
                ring2_out.push(VolatileRing2Effect::SetEntityTransformDelta {
                    entity_id: *entity_id,
                    delta_pos_y: *delta_pos_y,
                    delta_yaw_rad: *delta_yaw_rad,
                });
            }
            LogicEffect::SetComponentProp {
                component_id,
                field_id,
                value,
            } if src_kind == LogicNodeKind::Timer
                && *field_id == edit_field_id::LIGHT_COLOR_RGBA =>
            {
                if let PropValue::F32x4(rgba) = value {
                    ring2_out.push(VolatileRing2Effect::SetLightIntensityOverride {
                        component_id: *component_id,
                        intensity: rgba[3],
                    });
                }
            }
            LogicEffect::SetComponentProp {
                component_id,
                field_id,
                value,
            } if src_kind == LogicNodeKind::Timer
                && *field_id == edit_field_id::MATERIAL_EMISSIVE_RGBA =>
            {
                if let PropValue::F32x4(rgba) = value {
                    ring2_out.push(VolatileRing2Effect::SetMaterialEmissiveOverride {
                        component_id: *component_id,
                        emissive_rgb: [rgba[0], rgba[1], rgba[2]],
                    });
                }
            }
            LogicEffect::SetComponentEnabled {
                component_id,
                enabled,
            } => {
                let _ = push_ring1_rate_limited(
                    rate_budget,
                    ring1_out,
                    ring1_sources_out,
                    src_entity_id,
                    now,
                    Ring1DiscreteEffect::SetComponentEnabled {
                        component_id: *component_id,
                        enabled: *enabled,
                    },
                );
            }
            LogicEffect::SetComponentProp {
                component_id,
                field_id,
                value,
            } => {
                let _ = push_ring1_rate_limited(
                    rate_budget,
                    ring1_out,
                    ring1_sources_out,
                    src_entity_id,
                    now,
                    Ring1DiscreteEffect::SetComponentProp {
                        component_id: *component_id,
                        field_id: *field_id,
                        value: value.clone(),
                    },
                );
            }
            LogicEffect::SetNodeActive { entity_id, active } => {
                let _ = push_ring1_rate_limited(
                    rate_budget,
                    ring1_out,
                    ring1_sources_out,
                    src_entity_id,
                    now,
                    Ring1DiscreteEffect::SetNodeActive {
                        entity_id: *entity_id,
                        active: *active,
                    },
                );
            }
        }
    }
}
