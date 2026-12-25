//! Single-flight Desktop UI controller and background worker thread for D&D avatar import
//! (`.vrm`/`.glb`/`.gltf`/`.fbx`/`.blend`, s-1153 / s-1157).
//!
//! # Guarantees
//! - Runs file I/O, `.gltf`/`.fbx`/`.blend` GLB normalization, `s-1149` decoding, `assets-server`
//!   HTTP upload, `SpawnTicket` issuance, and `EditSpawnPrefab` publishing off the UI/render thread.
//! - Enforces single-flight concurrency (`MAX_IN_FLIGHT = 1`); concurrent drops while busy are
//!   rejected immediately with a clear status message.
//! - Enforces live room membership, authentication, `EDIT_SCENE` permission, and
//!   [`crate::api::operator::AssetsOperatorGate`] (`s-1101`) fail-closed before spawning a worker.
//! - Discards any delayed events on UI poll whenever [`AvatarImportFence`] no longer matches
//!   [`SharedState`].
//!
//! # Non-guarantees
//! - Batch multi-file parallel upload.
//! - Automatic wearing or Drive persistence (handled by `s-1154` / `s-1155`).

#![forbid(unsafe_code)]

use std::path::{Path, PathBuf};
use std::sync::mpsc::{self, Receiver, TryRecvError};
use std::sync::Arc;

use glam::{Quat, Vec3};

use crate::asset_decode_budget::AssetDecodeBudget;
use crate::inventory::publish_edit_proposal;
use crate::scene::SharedState;

use super::pipeline::{
    prepare_and_classify_avatar_drop, upload_and_build_avatar_prefab, AvatarImportFence,
    AvatarImportPrepareError, AvatarImportUploadError,
};
use super::quarantine::SupportedAvatarExt;

/// Events emitted by the background avatar import worker to the Desktop UI thread.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum AvatarImportEvent {
    Progress(&'static str),
    Summoned { blake3: String, op_id: u64 },
    RejectedNonAvatar { message: String },
    Failed { message: String },
}

/// UI-thread preconditions for accepting a dropped file.
pub struct DropStartArgs<'a> {
    pub path: PathBuf,
    pub inventory_live_allowed: bool,
    pub can_edit_scene: bool,
    pub zenoh: Option<&'a zenoh::Session>,
    pub shared: &'a Arc<SharedState>,
    pub summon_pose: Option<(Vec3, Quat)>,
}

/// Outcome of attempting to start a Desktop D&D avatar import.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum DropStartOutcome {
    Started(&'static str),
    Rejected(&'static str),
}

/// Single-flight UI-thread controller for Desktop D&D avatar import (s-1153).
#[derive(Default)]
pub struct AvatarImportController {
    active_hover_msg: Option<&'static str>,
    in_flight: Option<(AvatarImportFence, Receiver<AvatarImportEvent>)>,
}

impl AvatarImportController {
    pub fn new() -> Self {
        Self::default()
    }

    /// Record a hovered file and return the drop indicator toast message.
    pub fn on_hovered_file(&mut self, path: &Path) -> &'static str {
        let msg = if self.in_flight.is_some() {
            "Avatar import already in progress — wait before dropping another file"
        } else {
            match SupportedAvatarExt::from_path(path) {
                Some(SupportedAvatarExt::Vrm) => "Drop .vrm file to summon avatar in front of you",
                Some(SupportedAvatarExt::Glb) => "Drop .glb file to summon avatar in front of you",
                Some(SupportedAvatarExt::Gltf) => {
                    "Drop .gltf file to summon avatar in front of you"
                }
                Some(SupportedAvatarExt::Fbx) => "Drop .fbx file to summon avatar in front of you",
                Some(SupportedAvatarExt::Blend) => {
                    "Drop .blend file to convert via local Blender CLI and summon avatar"
                }
                None => "Unsupported file type (drop .vrm, .glb, .gltf, .fbx, or .blend)",
            }
        };
        self.active_hover_msg = Some(msg);
        msg
    }

    /// Clear hover indicator when the drag leaves the window or is cancelled, returning the
    /// exact hover hint message that was shown so unrelated toasts are preserved.
    pub fn on_hovered_cancelled(&mut self) -> Option<&'static str> {
        self.active_hover_msg.take()
    }

    /// True while a background import worker is currently running.
    #[cfg(test)]
    pub fn is_busy(&self) -> bool {
        self.in_flight.is_some()
    }

    /// Cancel and drop any in-flight worker receiver (used on leave / logout / shutdown).
    pub fn cancel(&mut self) {
        self.active_hover_msg = None;
        self.in_flight = None;
    }

    /// Validate preconditions fail-closed and spawn a single background import worker.
    pub fn try_start_drop(&mut self, args: DropStartArgs<'_>) -> DropStartOutcome {
        self.active_hover_msg = None;
        if self.in_flight.is_some() {
            return DropStartOutcome::Rejected(
                "Avatar import already in progress (wait for current drop)",
            );
        }
        if SupportedAvatarExt::from_path(&args.path).is_none() {
            return DropStartOutcome::Rejected(
                "Unsupported file type (drop .vrm, .glb, .gltf, .fbx, or .blend)",
            );
        }
        if !args.inventory_live_allowed {
            return DropStartOutcome::Rejected("Enter a live room before dropping an avatar");
        }
        if !args.can_edit_scene {
            return DropStartOutcome::Rejected(
                "Edit permission required to summon an avatar (view-only)",
            );
        }
        let Some(zenoh_session) = args.zenoh else {
            return DropStartOutcome::Rejected("Room bus not connected — join a live room first");
        };
        let (access_token, local_sub) = match args.shared.auth.lock() {
            Ok(g) => (g.access_token.clone(), g.local_sub.clone()),
            Err(_) => (None, None),
        };
        let (Some(access_token), Some(local_sub)) = (access_token, local_sub) else {
            return DropStartOutcome::Rejected("Sign in required before dropping an avatar");
        };
        let assets_url = args.shared.get_assets_url();
        if args
            .shared
            .check_assets_bearer_allowed(&assets_url)
            .is_err()
        {
            return DropStartOutcome::Rejected(
                "Avatar upload blocked by operator verification gate",
            );
        }
        let Some(wire_cap) = args.shared.wire_cap() else {
            return DropStartOutcome::Rejected("Room bus not ready — wait for room bind");
        };
        let Some((room_key, room_key_epoch)) = args.shared.live_room_aead() else {
            return DropStartOutcome::Rejected("Room encryption key not ready — rejoin room");
        };
        let Some((pos, rot)) = args.summon_pose else {
            return DropStartOutcome::Rejected("Camera pose unavailable for avatar summon");
        };
        let room_id = args.shared.get_room_id();
        let fence = AvatarImportFence::capture(args.shared);
        let shared = Arc::clone(args.shared);
        let session = zenoh_session.clone();
        let path = args.path;
        let (tx, rx) = mpsc::channel();
        self.in_flight = Some((fence, rx));

        let spawn_res = std::thread::Builder::new()
            .name("avatar-dnd-import".to_string())
            .spawn(move || {
                run_worker(
                    shared,
                    session,
                    fence,
                    path,
                    assets_url,
                    access_token,
                    room_id.to_string(),
                    local_sub,
                    wire_cap.to_string(),
                    *room_key,
                    room_key_epoch,
                    pos,
                    rot,
                    tx,
                );
            });
        if spawn_res.is_err() {
            self.in_flight = None;
            return DropStartOutcome::Rejected("Failed to start avatar import worker");
        }

        DropStartOutcome::Started("Validating dropped file...")
    }

    /// Poll completed/progress events from the background worker, discarding any stale results
    /// whose [`AvatarImportFence`] no longer matches [`SharedState`].
    pub fn poll(&mut self, shared: &SharedState) -> Vec<AvatarImportEvent> {
        let Some((fence, rx)) = self.in_flight.as_ref() else {
            return Vec::new();
        };
        if !fence.is_current(shared) {
            self.in_flight = None;
            return Vec::new();
        }
        let mut events = Vec::new();
        let mut finished = false;
        loop {
            match rx.try_recv() {
                Ok(ev) => {
                    let terminal = matches!(
                        ev,
                        AvatarImportEvent::Summoned { .. }
                            | AvatarImportEvent::RejectedNonAvatar { .. }
                            | AvatarImportEvent::Failed { .. }
                    );
                    events.push(ev);
                    if terminal {
                        finished = true;
                        break;
                    }
                }
                Err(TryRecvError::Empty) => break,
                Err(TryRecvError::Disconnected) => {
                    finished = true;
                    break;
                }
            }
        }
        if finished {
            self.in_flight = None;
        }
        events
    }

    /// Test helper: inject a synthetic in-flight channel with a specific fence.
    #[cfg(test)]
    pub(crate) fn inject_in_flight_for_test(
        &mut self,
        fence: AvatarImportFence,
        rx: Receiver<AvatarImportEvent>,
    ) {
        self.in_flight = Some((fence, rx));
    }
}

#[allow(clippy::too_many_arguments)]
fn run_worker(
    shared: Arc<SharedState>,
    session: zenoh::Session,
    fence: AvatarImportFence,
    path: PathBuf,
    assets_url: String,
    access_token: String,
    room_id: String,
    local_sub: String,
    wire_cap: String,
    room_key: [u8; alchemy_protocol::wire_aead::ROOM_KEY_LEN],
    room_key_epoch: u64,
    pos: Vec3,
    rot: Quat,
    tx: mpsc::Sender<AvatarImportEvent>,
) {
    let _ = tx.send(AvatarImportEvent::Progress("Decoding dropped 3D file..."));
    let mut budget = AssetDecodeBudget::from_env();
    let prepared = match prepare_and_classify_avatar_drop(&path, &mut budget) {
        Ok(p) => p,
        Err(AvatarImportPrepareError::NonAvatar(message)) => {
            if fence.is_current(&shared) {
                let _ = tx.send(AvatarImportEvent::RejectedNonAvatar { message });
            }
            return;
        }
        Err(err) => {
            log::warn!("avatar_import prepare failed: {err}");
            if fence.is_current(&shared) {
                let _ = tx.send(AvatarImportEvent::Failed {
                    message: format!("Drop rejected: {err}"),
                });
            }
            return;
        }
    };

    if !fence.is_current(&shared) {
        return;
    }
    let _ = tx.send(AvatarImportEvent::Progress("Uploading avatar to assets..."));
    let prefab = match upload_and_build_avatar_prefab(
        &shared,
        fence,
        &assets_url,
        &access_token,
        &room_id,
        &local_sub,
        pos,
        rot,
        &prepared,
    ) {
        Ok(p) => p,
        Err(AvatarImportUploadError::FenceExpired) => return,
        Err(err) => {
            log::warn!("avatar_import upload failed: {err}");
            if fence.is_current(&shared) {
                let _ = tx.send(AvatarImportEvent::Failed {
                    message: format!("Avatar upload failed: {err}"),
                });
            }
            return;
        }
    };

    if !fence.is_current(&shared) {
        return;
    }
    let _ = tx.send(AvatarImportEvent::Progress("Summoning avatar in room..."));

    let proposal = {
        let Ok(mut gate) = shared.intent_session.lock() else {
            if fence.is_current(&shared) {
                let _ = tx.send(AvatarImportEvent::Failed {
                    message: "Avatar summon failed: intent session unavailable".to_string(),
                });
            }
            return;
        };
        let Some(intent) = gate.as_mut() else {
            if fence.is_current(&shared) {
                let _ = tx.send(AvatarImportEvent::Failed {
                    message: "Avatar summon failed: no active room intent session".to_string(),
                });
            }
            return;
        };
        let base_scene_rev = shared
            .last_edit_scene_rev
            .lock()
            .ok()
            .and_then(|g| *g)
            .unwrap_or(0);
        intent.sign_edit_spawn_prefab(&room_id, base_scene_rev, prefab)
    };

    if alchemy_protocol::Message::encoded_len(&proposal)
        > alchemy_protocol::decode_limits::MAX_INPUT_BYTES
    {
        if fence.is_current(&shared) {
            let _ = tx.send(AvatarImportEvent::Failed {
                message: "Avatar summon failed: prefab exceeds wire limit".to_string(),
            });
        }
        return;
    }

    if !fence.is_current(&shared) {
        return;
    }

    let op_id = proposal.op_id;
    match publish_edit_proposal(
        &session,
        &room_id,
        &wire_cap,
        &room_key,
        room_key_epoch,
        &proposal,
    ) {
        Ok(()) => {
            if fence.is_current(&shared) {
                shared
                    .avatar_wear
                    .insert_skinned_mesh(prepared.blake3.clone(), Arc::new(prepared.mesh));
                let _ = tx.send(AvatarImportEvent::Summoned {
                    blake3: prepared.blake3,
                    op_id,
                });
            }
        }
        Err(_) => {
            log::warn!("avatar_import publish EditSpawnPrefab failed");
            if fence.is_current(&shared) {
                let _ = tx.send(AvatarImportEvent::Failed {
                    message: "Avatar summon failed: room edit publish error".to_string(),
                });
            }
        }
    }
}
