//! External `Entity` / `Component` reference (`s-905` `HeldRefGrab`) pre-validation (s-914).

#![forbid(unsafe_code)]

use alchemy_protocol::edit_field_id;

use super::super::formula_graph::FormulaGraph;
use super::super::formula_types::{FormulaOp, FormulaValueType};
use super::{FormulaExternalRef, FormulaExternalRefPlan, FormulaExternalRefReject};
use crate::scene_store::{ComponentId, ComponentKind, ComponentRole, PropValue, SceneStore};

/// Validate binding an external `Entity` or `Component` reference (`s-905` `HeldRefGrab`)
/// onto a `FormulaNode` (fail-closed on dead/detached/incompatible/self-rewrite targets).
pub fn can_bind_external_ref(
    store: &SceneStore,
    graph: &FormulaGraph,
    node_cid: ComponentId,
    external_ref: FormulaExternalRef,
) -> Result<FormulaExternalRefPlan, FormulaExternalRefReject> {
    if graph.quarantined_nodes.binary_search(&node_cid).is_ok() {
        return Err(FormulaExternalRefReject::NodeQuarantined);
    }
    let node = graph
        .find_node(node_cid)
        .ok_or(FormulaExternalRefReject::NodeNotFound)?;

    match external_ref {
        FormulaExternalRef::Entity(eid) => {
            if eid == 0 || !store.is_live(eid) {
                return Err(FormulaExternalRefReject::ReferenceNotLive);
            }
            let field_id = match node.op {
                FormulaOp::OnGrabStart
                | FormulaOp::OnGrabEnd
                | FormulaOp::OnContactEnter
                | FormulaOp::OnContactExit
                | FormulaOp::OnGazeEnter
                | FormulaOp::OnGazeExit => edit_field_id::FORMULA_NODE_SOURCE_ENTITY,
                FormulaOp::SetNodeActive | FormulaOp::DriveTransformDelta => {
                    edit_field_id::FORMULA_NODE_TARGET_ENTITY
                }
                FormulaOp::Const if node.value_type == FormulaValueType::EntityRef => {
                    edit_field_id::FORMULA_NODE_SOURCE_ENTITY
                }
                _ => return Err(FormulaExternalRefReject::TypeMismatch),
            };
            Ok(FormulaExternalRefPlan {
                target_entity_id: node.owner_entity_id,
                target_component_id: node.component_id,
                field_id,
                value: PropValue::EntityRef(eid),
            })
        }
        FormulaExternalRef::Component {
            owner_entity_id,
            component_id,
            kind,
        } => {
            if owner_entity_id == 0 || component_id == 0 || !store.is_live(owner_entity_id) {
                return Err(FormulaExternalRefReject::ReferenceNotLive);
            }
            let Some(comp) = store.component(component_id) else {
                return Err(FormulaExternalRefReject::ReferenceNotLive);
            };
            if !comp.attached || comp.owner != owner_entity_id || comp.kind != kind {
                return Err(FormulaExternalRefReject::ComponentNotAttached);
            }
            let is_logic_role = comp.kind.role() == ComponentRole::Logic;

            match node.op {
                FormulaOp::ReadComponentField => {
                    if is_logic_role {
                        return Err(FormulaExternalRefReject::SelfRewriteForbidden);
                    }
                    Ok(FormulaExternalRefPlan {
                        target_entity_id: node.owner_entity_id,
                        target_component_id: node.component_id,
                        field_id: edit_field_id::FORMULA_NODE_IN_A,
                        value: PropValue::ComponentRef(component_id),
                    })
                }
                FormulaOp::OnButtonPress => {
                    if comp.kind != ComponentKind::Button {
                        return Err(FormulaExternalRefReject::TypeMismatch);
                    }
                    Ok(FormulaExternalRefPlan {
                        target_entity_id: node.owner_entity_id,
                        target_component_id: node.component_id,
                        field_id: edit_field_id::FORMULA_NODE_IN_A,
                        value: PropValue::ComponentRef(component_id),
                    })
                }
                FormulaOp::DriveField | FormulaOp::SetField => {
                    if is_logic_role {
                        return Err(FormulaExternalRefReject::SelfRewriteForbidden);
                    }
                    Ok(FormulaExternalRefPlan {
                        target_entity_id: node.owner_entity_id,
                        target_component_id: node.component_id,
                        field_id: edit_field_id::FORMULA_NODE_TARGET_COMPONENT,
                        value: PropValue::ComponentRef(component_id),
                    })
                }
                FormulaOp::SetVar => {
                    if graph.quarantined_nodes.binary_search(&component_id).is_ok() {
                        return Err(FormulaExternalRefReject::NodeQuarantined);
                    }
                    let Some(sv) = graph.find_node(component_id) else {
                        return Err(FormulaExternalRefReject::TypeMismatch);
                    };
                    if sv.op != FormulaOp::StateVar
                        || sv.root_entity_id != node.root_entity_id
                        || sv.value_type != node.value_type
                    {
                        return Err(FormulaExternalRefReject::TypeMismatch);
                    }
                    Ok(FormulaExternalRefPlan {
                        target_entity_id: node.owner_entity_id,
                        target_component_id: node.component_id,
                        field_id: edit_field_id::FORMULA_NODE_TARGET_COMPONENT,
                        value: PropValue::ComponentRef(component_id),
                    })
                }
                FormulaOp::Const if node.value_type == FormulaValueType::ComponentRef => {
                    Ok(FormulaExternalRefPlan {
                        target_entity_id: node.owner_entity_id,
                        target_component_id: node.component_id,
                        field_id: edit_field_id::FORMULA_NODE_TARGET_COMPONENT,
                        value: PropValue::ComponentRef(component_id),
                    })
                }
                _ => Err(FormulaExternalRefReject::UnsupportedNodeOp),
            }
        }
    }
}
