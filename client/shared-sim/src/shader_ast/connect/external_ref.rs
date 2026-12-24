//! External `Texture2D` (`s-905` `HeldRefGrab`) reference pre-validation for `ShaderNode` (s-1052).

#![forbid(unsafe_code)]

use alchemy_protocol::edit_field_id;

use super::super::graph::ShaderGraph;
use super::super::types::ShaderOp;
use super::{ShaderExternalRef, ShaderExternalRefPlan, ShaderExternalRefReject};
use crate::scene_store::{ComponentId, ComponentRole, PropValue, SceneStore};

/// Validate binding an external `s-905` `HeldRefGrab` onto a `ShaderNode` (fail-closed).
///
/// Currently accepts only live, attached, enabled `ComponentRole::Texture` (`Texture2D`)
/// references onto `ShaderOp::ParamTexture` (`SHADER_NODE_TEXTURE_REF`).
pub fn can_bind_shader_external_ref(
    store: &SceneStore,
    graph: &ShaderGraph,
    node_cid: ComponentId,
    external_ref: ShaderExternalRef,
) -> Result<ShaderExternalRefPlan, ShaderExternalRefReject> {
    if graph.quarantined_nodes.binary_search(&node_cid).is_ok() {
        return Err(ShaderExternalRefReject::NodeQuarantined);
    }
    let node = graph
        .find_node(node_cid)
        .ok_or(ShaderExternalRefReject::NodeNotFound)?;
    if !node.enabled {
        return Err(ShaderExternalRefReject::NodeDisabled);
    }

    match external_ref {
        ShaderExternalRef::Entity(_) => Err(ShaderExternalRefReject::TypeMismatch),
        ShaderExternalRef::Component {
            owner_entity_id,
            component_id,
            kind,
        } => {
            if owner_entity_id == 0 || component_id == 0 || !store.is_live(owner_entity_id) {
                return Err(ShaderExternalRefReject::ReferenceNotLive);
            }
            let Some(comp) = store.component(component_id) else {
                return Err(ShaderExternalRefReject::ReferenceNotLive);
            };
            if !comp.attached || comp.owner != owner_entity_id || comp.kind != kind {
                return Err(ShaderExternalRefReject::ComponentNotAttached);
            }
            if !comp.enabled {
                return Err(ShaderExternalRefReject::ComponentDisabled);
            }
            match node.op {
                ShaderOp::ParamTexture => {
                    if comp.kind.role() != ComponentRole::Texture {
                        return Err(ShaderExternalRefReject::TypeMismatch);
                    }
                    Ok(ShaderExternalRefPlan {
                        target_entity_id: node.owner_entity_id,
                        target_component_id: node.component_id,
                        field_id: edit_field_id::SHADER_NODE_TEXTURE_REF,
                        value: PropValue::ComponentRef(component_id),
                    })
                }
                _ => Err(ShaderExternalRefReject::UnsupportedNodeOp),
            }
        }
    }
}
