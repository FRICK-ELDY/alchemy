//! Self-contained subtree Prefab document with relative TRS poses (S13 / S19).

use std::collections::{HashMap, HashSet};

use super::super::op::PropValue;
use super::super::store::SceneStore;
use super::super::EntityId;
use super::export::{export_subtree_prefab, SubtreePrefab};
use super::wire::prop_value_to_spawn_proto;

/// World-space TRS pose paired with a [`super::PrefabNode`] for Drive Prefab persistence & Take Out (S13).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct PrefabNodeTrs {
    pub translation: [f64; 3],
    pub rotation: [f64; 4],
    pub scale: [f64; 3],
}

impl Default for PrefabNodeTrs {
    fn default() -> Self {
        Self {
            translation: [0.0, 0.0, 0.0],
            rotation: [0.0, 0.0, 0.0, 1.0],
            scale: [1.0, 1.0, 1.0],
        }
    }
}

impl PrefabNodeTrs {
    /// True when all components are finite, scale is within `(0, 1000]`, and rotation is non-zero.
    #[inline]
    pub fn is_valid(&self) -> bool {
        let q_len_sq = self.rotation[0] * self.rotation[0]
            + self.rotation[1] * self.rotation[1]
            + self.rotation[2] * self.rotation[2]
            + self.rotation[3] * self.rotation[3];
        self.translation.iter().all(|v| v.is_finite())
            && self.rotation.iter().all(|v| v.is_finite())
            && self
                .scale
                .iter()
                .all(|v| v.is_finite() && *v > 0.0 && *v <= 1000.0)
            && q_len_sq.is_finite()
            && q_len_sq >= 1e-12
    }

    /// Normalize quaternion to unit length (returns `None` if invalid).
    pub fn normalized(&self) -> Option<Self> {
        if !self.is_valid() {
            return None;
        }
        let inv = (self.rotation[0] * self.rotation[0]
            + self.rotation[1] * self.rotation[1]
            + self.rotation[2] * self.rotation[2]
            + self.rotation[3] * self.rotation[3])
            .sqrt()
            .recip();
        Some(Self {
            translation: self.translation,
            rotation: [
                self.rotation[0] * inv,
                self.rotation[1] * inv,
                self.rotation[2] * inv,
                self.rotation[3] * inv,
            ],
            scale: self.scale,
        })
    }
}

/// Self-contained subtree Prefab document combining sparse [`SubtreePrefab`] with relative TRS poses (S13 / S19).
#[derive(Clone, Debug, PartialEq)]
pub struct SubtreePrefabDocument {
    pub prefab: SubtreePrefab,
    /// Relative poses aligned 1:1 with `prefab.nodes` (root translation normalized to `[0, 0, 0]`).
    pub poses: Vec<(EntityId, PrefabNodeTrs)>,
    /// Additive 128-bit persistent identities aligned 1:1 with `prefab.nodes` (Phase 1b
    /// non-guarantee: not yet carried on wire/v2 JSON and re-derived from `entity_id` embed on decode · S19).
    pub stable_uuids: Vec<(EntityId, [u8; 16])>,
}

/// Export a live subtree + relative poses (root translated to origin) for Drive Prefab save (S13).
pub fn export_subtree_prefab_document(
    store: &SceneStore,
    root: EntityId,
    mut pose_of: impl FnMut(EntityId) -> Option<PrefabNodeTrs>,
) -> Option<SubtreePrefabDocument> {
    let prefab = export_subtree_prefab(store, root)?;
    let root_origin = pose_of(root)
        .and_then(|t| t.normalized())
        .map(|t| t.translation)
        .unwrap_or([0.0, 0.0, 0.0]);
    let mut poses = Vec::with_capacity(prefab.nodes.len());
    let mut stable_uuids = Vec::with_capacity(prefab.nodes.len());
    for node in &prefab.nodes {
        let raw = pose_of(node.entity_id)
            .and_then(|t| t.normalized())
            .unwrap_or_default();
        let rel = PrefabNodeTrs {
            translation: [
                raw.translation[0] - root_origin[0],
                raw.translation[1] - root_origin[1],
                raw.translation[2] - root_origin[2],
            ],
            rotation: raw.rotation,
            scale: raw.scale,
        };
        if !rel.is_valid() {
            return None;
        }
        poses.push((node.entity_id, rel));
        stable_uuids.push((
            node.entity_id,
            crate::ids::stable_uuid_to_bytes(crate::ids::stable_from_entity_id(node.entity_id)),
        ));
    }
    Some(SubtreePrefabDocument {
        prefab,
        poses,
        stable_uuids,
    })
}

impl SubtreePrefabDocument {
    /// Collect `(local_entity_id, blake3_hex, trs)` for every node carrying a mesh BLAKE3 (S13).
    pub fn mesh_children(&self) -> Vec<(EntityId, String, PrefabNodeTrs)> {
        let pose_map: HashMap<EntityId, PrefabNodeTrs> = self.poses.iter().copied().collect();
        let mut out = Vec::new();
        for node in &self.prefab.nodes {
            if let Some((_, PropValue::Bytes(b))) = node
                .props
                .iter()
                .find(|(k, _)| *k == alchemy_protocol::edit_field_id::BLAKE3)
            {
                if let Ok(hex) = std::str::from_utf8(b) {
                    if hex.len() == 64 && hex.bytes().all(|c| c.is_ascii_hexdigit()) {
                        let trs = pose_map.get(&node.entity_id).copied().unwrap_or_default();
                        out.push((node.entity_id, hex.to_ascii_lowercase(), trs));
                    }
                }
            }
        }
        out
    }

    /// Collect `(local_id, blake3_hex, trs)` for every node BLAKE3 and every component asset URI
    /// (`StaticMesh` / `Texture2D` / `AvatarRoot`, s-1155) for `schema_version: 2` Drive saves.
    pub fn referenced_blob_children(&self) -> Vec<(String, String, PrefabNodeTrs)> {
        let pose_map: HashMap<EntityId, PrefabNodeTrs> = self.poses.iter().copied().collect();
        let mut out: Vec<(String, String, PrefabNodeTrs)> = self
            .mesh_children()
            .into_iter()
            .map(|(eid, b3, trs)| (eid.to_string(), b3, trs))
            .collect();
        let mut used_ids: HashSet<String> = out.iter().map(|(id, _, _)| id.clone()).collect();
        for comp in &self.prefab.components {
            for (k, v) in &comp.props {
                if !matches!(
                    *k,
                    alchemy_protocol::edit_field_id::STATIC_MESH_ASSET_URI
                        | alchemy_protocol::edit_field_id::TEXTURE_2D_ASSET_URI
                        | alchemy_protocol::edit_field_id::AVATAR_ASSET_URI
                ) {
                    continue;
                }
                let PropValue::Bytes(raw) = v else {
                    continue;
                };
                let Some(canonical) = alchemy_protocol::decode_asset_uri(raw) else {
                    continue;
                };
                if let Ok(alchemy_protocol::AssetUriRef::Blob { blake3_hex, .. }) =
                    alchemy_protocol::parse_asset_uri(&canonical)
                {
                    let local_id = format!("comp_{}_{}", comp.component_id, k);
                    if used_ids.insert(local_id.clone()) {
                        let trs = pose_map.get(&comp.owner).copied().unwrap_or_default();
                        out.push((local_id, blake3_hex.to_ascii_lowercase(), trs));
                    }
                }
            }
        }
        out
    }

    /// Return the first enabled `AvatarRoot`'s lowercase 64-hex `blake3`, if present (s-1155).
    pub fn avatar_root_blake3(&self) -> Option<String> {
        for comp in &self.prefab.components {
            if !comp.enabled || comp.kind != super::super::ComponentKind::AvatarRoot {
                continue;
            }
            for (k, v) in &comp.props {
                if *k != alchemy_protocol::edit_field_id::AVATAR_ASSET_URI {
                    continue;
                }
                if let PropValue::Bytes(raw) = v {
                    if let Some(canonical) = alchemy_protocol::decode_asset_uri(raw) {
                        if let Ok(alchemy_protocol::AssetUriRef::Blob { blake3_hex, .. }) =
                            alchemy_protocol::parse_asset_uri(&canonical)
                        {
                            return Some(blake3_hex.to_ascii_lowercase());
                        }
                    }
                }
            }
        }
        None
    }

    /// Stamp `AVATAR_OWNER_SUB = owner_sub` onto every `AvatarRoot` component in this document
    /// (used when taking out or auto-restoring an avatar Prefab from Drive; s-1155).
    ///
    /// Returns `true` if at least one `AvatarRoot` component was updated; returns `false`
    /// without mutation if `owner_sub` is invalid or no `AvatarRoot` is present.
    pub fn stamp_avatar_root_owner_sub(&mut self, owner_sub: &str) -> bool {
        if !alchemy_protocol::is_valid_non_empty_avatar_owner_sub(owner_sub) {
            return false;
        }
        let mut updated = false;
        let encoded = PropValue::Bytes(owner_sub.as_bytes().to_vec());
        for comp in &mut self.prefab.components {
            if comp.kind != super::super::ComponentKind::AvatarRoot {
                continue;
            }
            if let Some((_, val)) = comp
                .props
                .iter_mut()
                .find(|(k, _)| *k == alchemy_protocol::edit_field_id::AVATAR_OWNER_SUB)
            {
                *val = encoded.clone();
            } else {
                comp.props.push((
                    alchemy_protocol::edit_field_id::AVATAR_OWNER_SUB,
                    encoded.clone(),
                ));
            }
            updated = true;
        }
        updated
    }

    /// Encode this document into a wire [`alchemy_protocol::EditSpawnPrefab`] proposal payload (S13).
    pub fn to_edit_spawn_prefab(
        &self,
        parent_entity_id: u32,
        offset: [f64; 3],
        spawn_ticket: String,
    ) -> alchemy_protocol::EditSpawnPrefab {
        let pose_map: HashMap<EntityId, PrefabNodeTrs> = self.poses.iter().copied().collect();
        let node_set: HashSet<EntityId> = self.prefab.nodes.iter().map(|n| n.entity_id).collect();
        let nodes = self
            .prefab
            .nodes
            .iter()
            .map(|n| {
                let trs = pose_map.get(&n.entity_id).copied().unwrap_or_default();
                let parent_local_id = if n.entity_id == self.prefab.root_entity_id {
                    0
                } else {
                    n.parent.filter(|p| node_set.contains(p)).unwrap_or(0)
                };
                let blake3 = n
                    .props
                    .iter()
                    .find_map(|(k, v)| {
                        if *k == alchemy_protocol::edit_field_id::BLAKE3 {
                            if let PropValue::Bytes(b) = v {
                                return std::str::from_utf8(b).ok().map(str::to_ascii_lowercase);
                            }
                        }
                        None
                    })
                    .unwrap_or_default();
                let props = n
                    .props
                    .iter()
                    .map(|(k, v)| prop_value_to_spawn_proto(*k, v))
                    .collect();
                alchemy_protocol::PrefabSpawnNode {
                    local_entity_id: n.entity_id,
                    parent_local_id,
                    x: trs.translation[0],
                    y: trs.translation[1],
                    z: trs.translation[2],
                    qx: trs.rotation[0],
                    qy: trs.rotation[1],
                    qz: trs.rotation[2],
                    qw: trs.rotation[3],
                    sx: trs.scale[0],
                    sy: trs.scale[1],
                    sz: trs.scale[2],
                    blake3,
                    props,
                }
            })
            .collect();
        let components = self
            .prefab
            .components
            .iter()
            .map(|c| alchemy_protocol::PrefabSpawnComponent {
                local_component_id: c.component_id,
                owner_local_id: c.owner,
                component_kind: u32::from(c.kind.as_u16()),
                enabled: c.enabled,
                props: c
                    .props
                    .iter()
                    .map(|(k, v)| prop_value_to_spawn_proto(*k, v))
                    .collect(),
            })
            .collect();
        alchemy_protocol::EditSpawnPrefab {
            parent_entity_id,
            offset_x: offset[0],
            offset_y: offset[1],
            offset_z: offset[2],
            root_local_entity_id: self.prefab.root_entity_id,
            nodes,
            components,
            spawn_ticket,
            new_root_entity_id: 0,
            entity_remap: Vec::new(),
            component_remap: Vec::new(),
        }
    }
}
