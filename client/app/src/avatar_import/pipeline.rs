//! Generation fence, local prepare/classify pipeline (`.vrm`/`.glb`/`.gltf`/`.fbx`/`.blend`),
//! and `assets-server` upload + `AvatarRoot` prefab construction for Desktop D&D avatar import
//! (s-1153 / s-1157).
//!
//! # Guarantees
//! - Enforces [`AssetDecodeBudget`] and `s-1149` avatar structure classification before any
//!   network call.
//! - Enforces [`AvatarImportFence`] `(auth_work_epoch, room_generation, assets_gate_gen)` and
//!   [`crate::api::operator::AssetsOperatorGate`] (`s-1101`) fail-closed before every HTTP call.
//! - Never exposes Bearer JWTs or local filesystem full paths in returned errors.
//!
//! # Non-guarantees
//! - UI-thread event polling or Zenoh publishing (see `worker.rs`).

#![forbid(unsafe_code)]

use std::fmt;
use std::path::Path;

use alchemy_client_core::avatar_import::AvatarStructureClassification;
use alchemy_protocol::EditSpawnPrefab;
use glam::{Quat, Vec3};

use crate::asset_decode_budget::AssetDecodeBudget;
use crate::inventory::{issue_spawn_ticket, upload_blob, BlobUploadError, SpawnTicketError};
use crate::mesh::{load_skinned_mesh_from_glb_with_budget, CpuSkinnedMesh};
use crate::scene::SharedState;

use super::blend_bridge::{blend_to_normalized_glb, BlendBridgeConfig, BlendBridgeError};
use super::fbx::{fbx_to_normalized_glb, FbxImportError};
use super::gltf_pack::{pack_gltf_file_to_glb, GltfPackError};
use super::pose::{
    build_avatar_summon_prefab, format_non_avatar_rejection, AvatarSummonPrefabArgs,
};
use super::quarantine::{quarantine_dropped_file, QuarantineError, SupportedAvatarExt};

const GLB_UPLOAD_MIME: &str = "model/gltf-binary";

/// Generation fence `(auth_work_epoch, room_generation, assets_gate_gen)` for avatar D&D jobs.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct AvatarImportFence {
    pub auth_work_epoch: u64,
    pub room_generation: u64,
    pub assets_gate_gen: u64,
}

impl AvatarImportFence {
    /// Capture the current generation fence from [`SharedState`].
    pub fn capture(shared: &SharedState) -> Self {
        Self {
            auth_work_epoch: shared.auth_work_epoch(),
            room_generation: shared.avatar_rig_clear_epoch(),
            assets_gate_gen: shared.assets_operator_gate_gen(),
        }
    }

    /// True only while auth epoch, room lifecycle generation, Assets gate generation, exit state,
    /// and live `wire_cap` all remain valid.
    pub fn is_current(&self, shared: &SharedState) -> bool {
        shared.auth_work_is_current(self.auth_work_epoch)
            && shared.avatar_rig_clear_epoch() == self.room_generation
            && shared.assets_operator_gate_gen() == self.assets_gate_gen
            && !shared.presentation.exit_requested()
            && shared.wire_cap().is_some()
    }
}

/// Result of local quarantine, `.gltf` packing, and `s-1149` avatar structure classification.
#[derive(Clone, Debug)]
pub struct PreparedAvatarDrop {
    pub display_name: String,
    pub normalized_glb: Vec<u8>,
    pub blake3: String,
    pub mesh: CpuSkinnedMesh,
}

/// Fail-closed local preparation error (free of full paths and secrets).
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum AvatarImportPrepareError {
    Quarantine(QuarantineError),
    GltfPack(GltfPackError),
    Fbx(FbxImportError),
    BlendBridge(BlendBridgeError),
    DecodeFailed(String),
    NonAvatar(String),
}

impl fmt::Display for AvatarImportPrepareError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Quarantine(err) => write!(f, "{err}"),
            Self::GltfPack(err) => write!(f, "{err}"),
            Self::Fbx(err) => write!(f, "{err}"),
            Self::BlendBridge(err) => write!(f, "{err}"),
            Self::DecodeFailed(detail) => write!(f, "failed to decode 3D model ({detail})"),
            Self::NonAvatar(msg) => write!(f, "{msg}"),
        }
    }
}

impl std::error::Error for AvatarImportPrepareError {}

/// Fail-closed upload + prefab build error (free of JWTs and full paths).
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum AvatarImportUploadError {
    GateBlocked,
    FenceExpired,
    BlobUpload(BlobUploadError),
    SpawnTicket(SpawnTicketError),
    InvalidPrefab,
}

impl fmt::Display for AvatarImportUploadError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::GateBlocked => write!(f, "avatar upload blocked by operator verification gate"),
            Self::FenceExpired => write!(f, "avatar import cancelled (session changed)"),
            Self::BlobUpload(err) => write!(f, "{err}"),
            Self::SpawnTicket(err) => write!(f, "{err}"),
            Self::InvalidPrefab => write!(f, "failed to build avatar summon prefab"),
        }
    }
}

impl std::error::Error for AvatarImportUploadError {}

/// Run local file quarantine, `.gltf` → GLB packing, and `s-1149` avatar classification.
///
/// Non-avatar models fail closed with [`AvatarImportPrepareError::NonAvatar`] before any network
/// upload or `AvatarRoot` summon occurs.
pub fn prepare_and_classify_avatar_drop(
    path: &Path,
    budget: &mut AssetDecodeBudget,
) -> Result<PreparedAvatarDrop, AvatarImportPrepareError> {
    let quarantined =
        quarantine_dropped_file(path, budget).map_err(AvatarImportPrepareError::Quarantine)?;

    let normalized_glb = match quarantined.ext {
        SupportedAvatarExt::Vrm | SupportedAvatarExt::Glb => quarantined.raw_bytes,
        SupportedAvatarExt::Gltf => pack_gltf_file_to_glb(path, &quarantined.raw_bytes, budget)
            .map_err(AvatarImportPrepareError::GltfPack)?,
        SupportedAvatarExt::Fbx => fbx_to_normalized_glb(path, &quarantined.raw_bytes, budget)
            .map_err(AvatarImportPrepareError::Fbx)?,
        SupportedAvatarExt::Blend => blend_to_normalized_glb(
            &quarantined.raw_bytes,
            budget,
            &BlendBridgeConfig::default(),
        )
        .map_err(AvatarImportPrepareError::BlendBridge)?,
    };

    let mut decode_budget = AssetDecodeBudget::standard();
    decode_budget.max_input_bytes = budget.max_input_bytes;
    decode_budget.max_expanded_bytes = budget.max_expanded_bytes;
    decode_budget.max_vertices = budget.max_vertices;
    decode_budget.max_indices = budget.max_indices;
    decode_budget.max_image_pixels = budget.max_image_pixels;
    decode_budget.max_avatar_joints = budget.max_avatar_joints;
    decode_budget.max_avatar_morph_targets = budget.max_avatar_morph_targets;
    decode_budget.max_avatar_skeleton_depth = budget.max_avatar_skeleton_depth;

    let mesh = load_skinned_mesh_from_glb_with_budget(&normalized_glb, &mut decode_budget)
        .map_err(|err| AvatarImportPrepareError::DecodeFailed(sanitize_decode_error(&err)))?;

    if !matches!(mesh.classification, AvatarStructureClassification::Avatar) {
        return Err(AvatarImportPrepareError::NonAvatar(
            format_non_avatar_rejection(&mesh.classification),
        ));
    }

    let blake3 = blake3::hash(&normalized_glb).to_hex().to_string();
    Ok(PreparedAvatarDrop {
        display_name: quarantined.display_name,
        normalized_glb,
        blake3,
        mesh,
    })
}

/// Upload a prepared avatar GLB via `POST /api/v1/blobs`, issue a `SpawnTicket` via
/// `POST /api/v1/spawn_tickets`, and build the atomic `AvatarRoot` [`EditSpawnPrefab`].
#[allow(clippy::too_many_arguments)]
pub fn upload_and_build_avatar_prefab(
    shared: &SharedState,
    fence: AvatarImportFence,
    assets_url: &str,
    access_token: &str,
    room_id: &str,
    owner_sub: &str,
    pos: Vec3,
    rot: Quat,
    prepared: &PreparedAvatarDrop,
) -> Result<EditSpawnPrefab, AvatarImportUploadError> {
    if !fence.is_current(shared) {
        return Err(AvatarImportUploadError::FenceExpired);
    }
    if shared.check_assets_bearer_allowed(assets_url).is_err() {
        return Err(AvatarImportUploadError::GateBlocked);
    }

    let uploaded = upload_blob(
        assets_url,
        access_token,
        &prepared.normalized_glb,
        GLB_UPLOAD_MIME,
    )
    .map_err(AvatarImportUploadError::BlobUpload)?;

    if !fence.is_current(shared) {
        return Err(AvatarImportUploadError::FenceExpired);
    }
    if shared.check_assets_bearer_allowed(assets_url).is_err() {
        return Err(AvatarImportUploadError::GateBlocked);
    }

    let ticket = issue_spawn_ticket(
        assets_url,
        access_token,
        room_id,
        &[uploaded.blake3.as_str()],
    )
    .map_err(AvatarImportUploadError::SpawnTicket)?;

    if !fence.is_current(shared) {
        return Err(AvatarImportUploadError::FenceExpired);
    }

    let prefab = build_avatar_summon_prefab(&AvatarSummonPrefabArgs {
        display_name: &prepared.display_name,
        blake3: &uploaded.blake3,
        owner_sub,
        spawn_ticket: &ticket,
        pos,
        rot,
        mesh: &prepared.mesh,
    })
    .ok_or(AvatarImportUploadError::InvalidPrefab)?;

    Ok(prefab)
}

fn sanitize_decode_error(err: &anyhow::Error) -> String {
    const MAX_LEN: usize = 200;
    let raw = err.to_string();
    let cleaned: String = raw
        .chars()
        .map(|c| if c.is_control() { ' ' } else { c })
        .take(MAX_LEN)
        .collect();
    let trimmed = cleaned.trim();
    if trimmed.is_empty() {
        "decode error under safety budget".to_string()
    } else {
        trimmed.to_string()
    }
}
