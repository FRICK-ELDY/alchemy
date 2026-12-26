//! `SharedState` cross-thread state container definition.
//!
//! Guarantees: shared mutex/atomic ownership across Desktop, XR, Zenoh bus, and HTTP workers.
//! **s-1094:** hot-path readers use [`WorldTable::read`], [`PublishedArc::load`], and
//! [`VolatileOverrideTable::snapshot`]. Writer mutexes serialize apply / remount only.
//! Non-guarantees: wgpu ownership (`gpu`); low-frequency control mutexes stay mutex-backed.

use std::collections::{HashMap, HashSet};
use std::sync::atomic::{AtomicBool, AtomicU32, AtomicU64};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use crate::api::auth::AuthGate;
use crate::scene::pose_uniforms::{
    BoxDefs, CameraLook, EntityPose, InventorySpawnBatch, MeshRemountJob, MoveIntent,
    PendingRoomAead, PendingWorldMeshState,
};

use super::override_table::VolatileOverrideTable;
use super::published::PublishedArc;
use super::world_table::WorldTable;

pub struct SharedState {
    /// Local camera / aim follows this host entity (`LOCAL_USER_ROOT_UNSET` until Presence).
    pub local_user_root: AtomicU32,
    /// Active `room_id` for Zenoh keys (x0017). Mutex so Worlds catalog can retarget (x007c).
    pub room_id: Mutex<Arc<str>>,
    /// Zenoh key channel secret from Room Token (x004e); `None` until join.
    pub wire_cap: Mutex<Option<Arc<str>>>,
    /// Room AEAD key from Room Token (x0069); `None` until join.
    pub room_key: Mutex<Option<Arc<[u8; alchemy_protocol::wire_aead::ROOM_KEY_LEN]>>>,
    /// Room key epoch from Token (x007e); paired with `room_key` for AEAD AAD.
    pub room_key_epoch: AtomicU64,
    /// Hard KeyStale — UI must Rejoin / Leave (x007e / x00d5 grace fail).
    /// Soft epoch advance uses [`Self::pending_room_aead`] instead (seamless path).
    pub key_stale: AtomicBool,
    /// Next `(key, epoch)` while live still opens residual old ciphertext (x00d5).
    pub pending_room_aead: Mutex<Option<PendingRoomAead>>,
    /// Wire AEAD generation — bumped on pending commit / KeyStale / Leave (x00d5).
    pub bus_generation: AtomicU64,
    /// Next guest Room Token probe for epoch detection (x007e; ≈ host 15s sync).
    pub room_key_epoch_probe_at: Mutex<Option<Instant>>,
    /// Rate-limit AEAD-fail → Token refresh nudges.
    pub aead_key_refresh_nudge_at: Mutex<Option<Instant>>,
    /// Once true, manifest/frame/presence/input subscribers are running (x004e).
    /// Cleared on Leave and before re-attach after Zenoh reopen.
    pub room_bus_started: std::sync::atomic::AtomicBool,
    /// One-shot: allocate wrote new `ZENOH_TLS_*`; next `bind_room_after_join` must reopen.
    /// Env alone must not trigger reopen (would orphan subscribers on an already-running bus).
    pub mtls_reopen_pending: std::sync::atomic::AtomicBool,
    /// Raised by the Manifest apply (under the Manifest watermark lock) when the host generation
    /// advanced, lowered when [`Self::reset_for_host_generation`] finished renewing the Intent
    /// session (or on Leave). Voice (x0151) never arms while it is up.
    pub host_rotation_in_flight: std::sync::atomic::AtomicBool,
    /// World JWKS cache (retargeted when onboarding switches operator).
    pub world_jwks: Arc<alchemy_client_trust::WorldJwks>,
    /// World JWKS verifiers for Manifest path (needed for late Home→Join bus start).
    pub manifest_seal: Arc<alchemy_client_trust::ManifestSealVerifier>,
    pub host_attest: Arc<alchemy_client_trust::HostAttestationVerifier>,
    /// Mutable so onboarding Step1 can switch Official / Custom without restart.
    pub auth_url: Mutex<String>,
    pub world_url: Mutex<String>,
    pub assets_url: Mutex<String>,
    /// Saved for join / prefs; Zenoh open still happens at join time.
    pub zenoh_connect: Mutex<String>,
    /// Auth + Room Token gate (x0018). Intent publishes only when `room_token` is set.
    pub auth: Mutex<AuthGate>,
    /// Ed25519 Intent session while joined (x0023).
    pub intent_session: Mutex<Option<crate::sync::intent_session::IntentSession>>,
    /// Host-generation rotate: new key held here until Room Token arrives (x003e).
    /// Live publisher keeps `intent_session` (old key + old Token) until atomic commit.
    /// Install / clear only under lock order auth → intent_session → pending.
    pub pending_intent_session: Mutex<Option<crate::sync::intent_session::IntentSession>>,
    /// Earliest time + last wait for pending Token fetch backoff (world outage).
    pub pending_retry: Mutex<Option<(Instant, Duration)>>,
    /// Host Frame verify key from Manifest `host_pub` (x0023).
    pub host_pub: Mutex<Option<Vec<u8>>>,
    /// Last accepted Manifest `(host_generation, revision)` watermark (x003a).
    pub manifest_gen_rev: Mutex<Option<alchemy_protocol::generation_gate::GenRev>>,
    /// Monotonic tip of **accepted** `EditCommit.scene_rev` (host live tip; x00b3).
    /// Used as `EditProposal.base_scene_rev` — not overlay/Manifest revision; rejects do not update.
    pub last_edit_scene_rev: Mutex<Option<u64>>,
    /// Latest host-verified 32-byte `op_chain_hash` matching `last_edit_scene_rev` (S16).
    pub last_op_chain_hash: Mutex<[u8; 32]>,
    /// Highest verified `RenderFrame.scene_rev` observed on Frame/snapshot apply (P1-1).
    /// Used so Interest-enter catchup is skipped when the edit watermark is already caught up.
    pub last_observed_host_scene_rev: AtomicU64,
    /// Pending Room Save `EditProposal.op_id` awaiting `EditCommit` (x00b7).
    pub pending_save_op_id: Mutex<Option<u64>>,
    /// Latest Save status for Dash (`saved` / `forbidden` / `conflict` / …).
    pub room_save_status: Mutex<Option<String>>,
    /// Take out spawn batch: pending op_ids + status under one lock (#355).
    pub inventory_spawn_batch: Mutex<InventorySpawnBatch>,
    /// Last accepted Manifest `world_seal` for PlaceRead issuance (x006c).
    pub last_world_seal: Mutex<Option<String>>,
    /// Last accepted Presence watermark (x003a); generation must match Manifest.
    pub presence_gen_rev: Mutex<Option<alchemy_protocol::generation_gate::GenRev>>,
    /// Latest decoded PresenceState awaiting Manifest `host_pub` attestation (s-828).
    pub(crate) pending_presence: Mutex<crate::bus::presence::PendingPresenceSlot>,
    /// Zenoh liveliness token while joined (x0022 `sub`+`jti`). Drop/undeclare on leave.
    pub liveliness: Mutex<Option<zenoh::liveliness::LivelinessToken>>,
    /// Previous liveliness key retained one Intent put after refresh rebind (x0022).
    pub liveliness_prev: Mutex<Option<zenoh::liveliness::LivelinessToken>>,
    /// Entity poses + last applied frame tick (s-1094 lock-free readers).
    pub world: WorldTable,
    /// Wall time of last accepted host signal (Frame / Presence / Manifest). Empty-delta hosts do not advance `net_tick` (x0024).
    pub last_host_alive_at: Mutex<Option<Instant>>,
    /// Optional localhost Prometheus metrics (x0049); always present, server off unless env.
    pub metrics: Arc<crate::metrics::ClientMetrics>,
    /// Single-clock boot phase & milestone timing tracker (s-972).
    pub boot_timing: Arc<crate::boot_timing::BootTiming>,
    /// Manifest cuboid defs; ArcSwap publish on apply (x0027 / s-1094).
    pub box_defs: PublishedArc<BoxDefs>,
    /// Primary mesh entity id from Manifest (`blake3` entry); 0 until set.
    pub mesh_entity_id: AtomicU32,
    /// Scene mesh blake3 map for Inventory put-back (x006e); updated on Manifest.
    pub scene_meshes: Mutex<Vec<(u32, String)>>,
    /// Authenticated asset-load failure message for dash Home status (x0048). `None` when mesh came from assets GET or empty shell / no failure.
    pub asset_status: Mutex<Option<String>>,
    /// Cumulative world meshes for GPU remount (x007d / #354 / s-1094 ArcSwap readers).
    pub pending_world_mesh: PublishedArc<PendingWorldMeshState>,
    /// Bumped on each pending mesh mutation so Desktop + XR companion both remount.
    pub pending_mesh_epoch: AtomicU64,
    /// Successfully remounted blake3 set (multi-GLB); worker skips GET when hex is present.
    pub remounted_blake3: Mutex<HashSet<String>>,
    /// Active `mesh-remount` worker channel while joined (s-814 live StaticMesh enqueue).
    pub(crate) mesh_remount_tx: Mutex<Option<std::sync::mpsc::SyncSender<MeshRemountJob>>>,
    /// `(blake3, uri)` pairs already enqueued to `mesh_remount_tx` in the current room session (s-814).
    pub(crate) remount_enqueued_static_uris: Mutex<HashSet<(String, String)>>,
    /// Active `texture-fetch` worker channel while joined (s-1102 live `Texture2D` enqueue).
    pub(crate) texture_fetch_tx:
        Mutex<Option<std::sync::mpsc::SyncSender<super::texture_fetch::TextureFetchJob>>>,
    /// Generation-gated pending `Texture2D` uploads + deduplication / failure caches (s-1102).
    pub pending_textures: Mutex<super::texture_fetch::PendingTextureState>,
    /// Bumped on Leave and host-generation reset so in-flight remount GET results are discarded (x007d).
    pub remount_generation: AtomicU64,
    /// Bumped on Logout / Leave discard so in-flight auth-http workers abort before
    /// `ensure_running` / `join_room_with_access` commit (x007c).
    pub auth_work_epoch: AtomicU64,
    /// Pending pre-connect operator verification outcome `(auth_work_epoch, pre_connect_probe_gen, outcome)` (s-966 / s-993).
    /// Consumed by Desktop UI on boot, after operator switch, or after explicit retry when still signed out.
    pub pre_connect_notice: Mutex<Option<(u64, u64, PreConnectProbeOutcome)>>,
    /// Generation bumped whenever manual auth starts (`arm_auth_job`) so an in-flight
    /// pre-connect switch probe cannot overwrite manual login progress/errors (s-966).
    pub pre_connect_probe_gen: AtomicU64,
    /// Async boot Remember Me restore gate with generation and endpoint fencing (s-974).
    pub boot_restore: crate::api::operator::BootRestoreGate,
    /// Generation-fenced runtime Assets Bearer send gate scoped by `(auth_url, world_url, assets_url)` (s-1101).
    pub assets_operator_gate: crate::api::operator::AssetsOperatorGate,
    /// Operator-approved external Assets authorities fetched from connected `world-server` (s-1116).
    /// Cleared immediately on endpoint switch / logout so stale allowlists never survive site change.
    pub federated_asset_authorities: Mutex<Vec<crate::api::federation::AllowedAssetAuthority>>,
    pub look: Mutex<CameraLook>,
    pub intent: Mutex<MoveIntent>,
    /// XR ↔ Desktop present ownership (x0053). Desktop-only keeps `vr_active=false`.
    pub presentation: crate::surface::PresentationGate,
    /// XR → Desktop one-shot auth credentials (password not in SharedDashLogic).
    pub xr_auth_handoff: Mutex<Option<crate::surface::XrAuthHandoff>>,
    /// XR ↔ Desktop OS IME bridge (preedit / candidates / key inject · x0102).
    pub ime_bridge: crate::surface::ImeBridge,
    /// Dash logical state shared Desktop ↔ XR (x0053). Layout/hover stay per-surface.
    pub dash: Mutex<crate::system_ui::SharedDashStore>,
    /// XR → Desktop Inventory ops with selection payloads (x007f). Desktop owns HTTP/Zenoh.
    pub inventory_peer_actions: Mutex<Vec<crate::system_ui::InventoryPeerRequest>>,
    /// Queued Grab-release `POS_{X,Y,Z}` commits (Desktop / XR → Zenoh input publisher · #565).
    pub grab_release_commits: Mutex<Vec<crate::spatial_lens::inspector_edit::GrabReleasePosCommit>>,
    /// Last published `InputEvent.intent_seq` (used to floor `held_grab_min_seq` at Grab begin · #565).
    pub last_intent_seq: std::sync::atomic::AtomicU64,
    /// Last Room-frame `acked_intent_seq[local_slot]` (retained across Cell/LOD frames · #565).
    pub last_acked_intent_seq: std::sync::atomic::AtomicU64,
    /// Desktop → XR Drive list + inventory status (x007f). Scene meshes stay on `scene_meshes`.
    pub inventory_mirror: Mutex<crate::system_ui::InventoryMirror>,
    /// XR → Desktop Worlds / Join / Kick ops with payloads (x0124). Desktop owns HTTP/Zenoh.
    pub worlds_peer_actions: Mutex<Vec<crate::system_ui::WorldsPeerRequest>>,
    /// Desktop → XR Worlds catalog + status (x0124).
    pub worlds_mirror: Mutex<crate::system_ui::WorldsMirror>,
    /// On-demand local host-server child (Start session only; Join stays idle).
    pub host_supervisor: Arc<crate::host_supervisor::HostSupervisor>,
    /// Other Presence assignment `sub`s (x0080 handover candidate list; hint only).
    pub presence_peer_subs: Mutex<Vec<String>>,
    /// Peer `sub → (entity_id, session_pub)` from verified Presence (x014d; voice verify in x0151).
    pub presence_peer_sessions:
        Mutex<std::collections::HashMap<String, crate::peer_presence::PeerSession>>,
    /// Peer `sub → entity_id` of **every** other Presence assignment, whether or not the host has
    /// announced a `session_pub` yet (personal space, Voice UI and friend refresh; voice
    /// verification keeps using [`Self::presence_peer_sessions`]). Cleared on Leave.
    pub presence_peer_entities: Mutex<std::collections::HashMap<String, u32>>,
    /// Voice policy (mute / block / mic) + RAM-only report ring (x0151). Cleared on Leave.
    pub voice: crate::voice::control::VoiceRuntime,
    /// Zero-Base Epoch Prev/Curr snapshots + Hierarchy / X-Ray (Ring 3 view).
    pub epoch: crate::sync::epoch_view::EpochViewState,
    /// Local user_root / Grab prediction vs host authority (x00ab).
    pub owned_prediction: Mutex<crate::sync::owned_prediction::OwnedPrediction>,
    /// Lock-free Release/Acquire hint for whether a local Grab hold is active (#558; skips
    /// `WorldView::entity_holders` clone and `owned_prediction` lock on non-grab frames).
    pub has_held_grab: AtomicBool,
    /// Context Scale mode: empty-hand XR two-hand → UserRoot self scale (s-698 · Resonite-style).
    pub scale_mode: AtomicBool,
    /// Client-local UserRoot uniform scale multiplier (default 1.0 · s-698). Display / eye only.
    pub user_scale_uniform: Mutex<f32>,
    /// Grab-agnostic pending local ops + Release/Acquire emptiness gate (x00e6).
    /// Display only; never mutates Published / EpochSnapshotPair.
    /// Sole mutation API: [`crate::sync::pending_local_ops::PendingLocalGate`] methods.
    pub pending_local: crate::sync::pending_local_ops::PendingLocalGate,
    /// SoftLease chrome hints from EditCommit (x00f3). Display only; not physical Grab.
    pub soft_lease_hints: Mutex<crate::sync::soft_lease_hint::SoftLeaseHintTable>,
    /// Client read-only replica of Ring 1 sparse [`alchemy_shared_sim::SceneStore`] (S2).
    /// Readers load once per frame lock-free; writers publish via `ArcSwap::store`.
    pub scene_store: alchemy_shared_sim::SceneStoreSnapshot,
    /// In-flight client edits awaiting host `EditCommit` (S2; Published non-pollution).
    pub pending_edits: Mutex<alchemy_client_core::pending_edits::PendingEditOverlay>,
    /// Local collaborative Undo / Redo stack with 32-byte CAS preconditions (S9).
    pub undo_stack: Mutex<alchemy_client_core::undo_stack::UndoStack>,
    /// Latest Undo / Redo status message surfaced on the Context Radial (S9).
    pub undo_status: Mutex<Option<String>>,
    /// Queued XR Context Radial Undo / Redo requests drained by the Zenoh-owning App loop (S9).
    pub undo_requests: Mutex<Vec<alchemy_client_core::undo_stack::UndoFlightKind>>,
    /// XR Context Radial → Desktop Zenoh queue for grabbed-entity Duplicate (S11).
    pub duplicate_requests: Mutex<Vec<u32>>,
    /// Queued XR Spatial Lens commands drained by the Zenoh-owning App loop (S10).
    pub spatial_lens_commands: Mutex<Vec<crate::spatial_lens::SpatialLensCommand>>,
    /// Queued XR Context Radial shared SceneStore sync commands drained by Desktop (s-888).
    pub context_radial_commands: Mutex<Vec<crate::context_radial::SharedContextRadialCommand>>,
    /// CreateNode op_ids that should auto-attach a Light component upon host EditCommit (S13).
    pub pending_light_attach_ops: Mutex<HashSet<u64>>,
    /// CreateNode op_id → next s-736 +B hierarchy step after Commit (`box`…`render` chain).
    pub pending_procedural_box_macro_ops:
        Mutex<HashMap<u64, crate::spatial_lens::inspector_edit::ProceduralBoxMacroAwait>>,
    /// CreateNode op_ids that should Reparent `child` under the new entity after Commit (s-717).
    /// Value = child entity id to move; Reparent failure → orphan Despawn cleanup.
    pub pending_parent_create_ops: Mutex<HashMap<u64, u32>>,
    /// Reparent op_id → (new_parent, child, already_retried) for parent-create follow-up (s-717).
    /// SoftLease/RATE は `already_retried=false` のときだけ 1 回リトライ。それ以外の reject → Despawn。
    pub pending_parent_reparent_ops: Mutex<HashMap<u64, (u32, u32, bool)>>,
    /// Hierarchy selection request after parent-create Reparent accepts (new Empty parent · s-717).
    pub pending_hierarchy_select: Mutex<Option<u32>>,
    /// Local-authored `EditCommit` queue consumed by `SpatialLens` Formula two-phase Apply (s-912).
    pub formula_apply_commits: Mutex<Vec<alchemy_protocol::EditCommit>>,
    /// Local-authored `EditCommit` queue consumed by XR `SpatialLens` Formula / Shader two-phase Apply (s-1113).
    pub xr_formula_apply_commits: Mutex<Vec<alchemy_protocol::EditCommit>>,
    /// Transport publish outcomes for XR Formula / Shader two-phase Apply returned to XR `SpatialLens` (s-1113).
    pub xr_text_apply_publish_results: Mutex<Vec<crate::spatial_lens::XrTextApplyPublishResult>>,
    /// Local-authored `EditCommit` queue consumed by Optional-Profile AI box-row approval tracking (s-1002).
    #[cfg(feature = "ai-experimental")]
    pub ai_box_row_commits: Mutex<Vec<alchemy_protocol::EditCommit>>,
    /// Dual-AST Ring 2 volatile visual overrides (S24 / s-1094).
    pub volatile_visual_overrides: VolatileOverrideTable,
    /// FPS eye TRS frozen with [`Self::begin_display_frame`] (x0092; avoid N× lock per frame).
    /// Keyed by `local_user_root` id so Presence races cannot serve a stale anchor.
    pub(crate) eye_pose_cache: Mutex<Option<(u32, EntityPose)>>,
    /// Monotonic clear epoch bumped on Leave / host rotation / endpoint switch for local avatar rigs (s-1111).
    pub avatar_rig_clear_epoch: AtomicU64,
    /// Latest world-space local avatar anchors published by XR `XrFrameCore::step` (s-1111).
    pub local_xr_avatar_anchors: Mutex<Option<crate::scene::avatar_rig::LocalXrAvatarAnchors>>,
    /// Summoned-avatar wear queue, pending preview cleanups, and decoded mesh cache (s-1154).
    pub avatar_wear: crate::avatar_wear::AvatarWearSharedState,
}

/// Completed non-blocking pre-connect probe outcome fenced by epoch, probe generation,
/// UI status generation, and normalized `(auth_url, world_url, assets_url)` (s-966 / s-993 / s-1101).
#[derive(Clone, Debug)]
pub struct PreConnectProbeOutcome {
    pub auth_url: String,
    pub world_url: String,
    pub assets_url: String,
    pub assets_gate_gen: u64,
    pub status_generation: u64,
    pub decision: crate::api::operator::PreConnectDecision,
    pub notice: Option<crate::api::operator::PreConnectNotice>,
}

impl SharedState {
    /// Current pre-connect probe generation (s-966).
    pub fn pre_connect_probe_gen(&self) -> u64 {
        self.pre_connect_probe_gen
            .load(std::sync::atomic::Ordering::Acquire)
    }

    /// Invalidate any in-flight or queued pre-connect probe outcome (e.g. when manual login or retry starts).
    pub fn invalidate_pre_connect_probe(&self) {
        self.pre_connect_probe_gen
            .fetch_add(1, std::sync::atomic::Ordering::AcqRel);
        if let Ok(mut slot) = self.pre_connect_notice.lock() {
            *slot = None;
        }
    }

    /// Store a pre-connect verification outcome if `(epoch, probe_gen)` are still current (s-966 / s-993).
    pub fn set_pre_connect_probe_outcome(
        &self,
        epoch: u64,
        probe_gen: u64,
        outcome: PreConnectProbeOutcome,
    ) {
        if !self.auth_work_is_current(epoch) || self.pre_connect_probe_gen() != probe_gen {
            return;
        }
        if let Ok(mut slot) = self.pre_connect_notice.lock() {
            *slot = Some((epoch, probe_gen, outcome));
        }
    }

    /// Take the pending pre-connect outcome only if its `(epoch, probe_gen)` match current (s-966 / s-993).
    pub fn take_pre_connect_probe_outcome_if_current(&self) -> Option<PreConnectProbeOutcome> {
        let current_epoch = self.auth_work_epoch();
        let current_gen = self.pre_connect_probe_gen();
        let mut slot = self.pre_connect_notice.lock().ok()?;
        match slot.take() {
            Some((epoch, probe_gen, outcome))
                if epoch == current_epoch && probe_gen == current_gen =>
            {
                Some(outcome)
            }
            _ => None,
        }
    }

    /// True while a boot Remember Me restore is still running for the current generation (s-974).
    #[cfg(test)]
    pub fn boot_restore_in_flight(&self) -> bool {
        self.boot_restore.is_in_flight()
    }

    /// True while a boot Remember Me restore is either in flight or has an unconsumed
    /// completed result queued for the UI thread (s-974).
    pub fn boot_restore_active(&self) -> bool {
        self.boot_restore.is_active()
    }

    /// Cancel any in-flight or queued boot Remember Me restore so late results cannot commit (s-974).
    pub fn cancel_boot_restore(&self) {
        self.boot_restore.cancel();
    }

    /// Check whether a boot Remember Me restore for `(gen, auth_url, world_url, assets_url, epoch)` is still current.
    pub fn boot_restore_is_current(
        &self,
        gen: u64,
        auth_url: &str,
        world_url: &str,
        assets_url: &str,
        auth_work_epoch: u64,
    ) -> bool {
        self.boot_restore.is_current(
            gen,
            auth_url,
            world_url,
            assets_url,
            &self.get_auth_url(),
            &self.get_world_url(),
            &self.get_assets_url(),
            auth_work_epoch,
            self.auth_work_epoch(),
            self.presentation.exit_requested(),
        )
    }

    /// Take the completed boot Remember Me restore evaluation if still current (s-974 / s-1101).
    pub fn take_boot_restore_if_current(
        &self,
    ) -> Option<crate::api::operator::CompletedBootRestore> {
        self.boot_restore.take_if_current(
            &self.get_auth_url(),
            &self.get_world_url(),
            &self.get_assets_url(),
            self.auth_work_epoch(),
            self.presentation.exit_requested(),
        )
    }
}

#[cfg(test)]
impl SharedState {
    /// Construct an offline, non-network `SharedState` shell for unit tests.
    pub fn new_for_test() -> Self {
        let jwks = Arc::new(alchemy_client_trust::WorldJwks::new("http://127.0.0.1:1"));
        let seal = Arc::new(alchemy_client_trust::ManifestSealVerifier::new(
            Arc::clone(&jwks),
            "test-room",
        ));
        let attest = Arc::new(alchemy_client_trust::HostAttestationVerifier::new(
            Arc::clone(&jwks),
            "test-room",
        ));
        Self {
            local_user_root: AtomicU32::new(crate::scene::LOCAL_USER_ROOT_UNSET),
            room_id: Mutex::new(Arc::<str>::from("test-room")),
            wire_cap: Mutex::new(None),
            room_key: Mutex::new(None),
            room_key_epoch: AtomicU64::new(0),
            key_stale: AtomicBool::new(false),
            pending_room_aead: Mutex::new(None),
            bus_generation: AtomicU64::new(0),
            room_key_epoch_probe_at: Mutex::new(None),
            aead_key_refresh_nudge_at: Mutex::new(None),
            room_bus_started: AtomicBool::new(false),
            mtls_reopen_pending: AtomicBool::new(false),
            host_rotation_in_flight: AtomicBool::new(false),
            world_jwks: jwks,
            manifest_seal: seal,
            host_attest: attest,
            auth_url: Mutex::new(String::new()),
            world_url: Mutex::new(String::new()),
            assets_url: Mutex::new(String::new()),
            zenoh_connect: Mutex::new(String::new()),
            auth: Mutex::new(AuthGate::default()),
            intent_session: Mutex::new(None),
            pending_intent_session: Mutex::new(None),
            pending_retry: Mutex::new(None),
            host_pub: Mutex::new(None),
            manifest_gen_rev: Mutex::new(None),
            last_edit_scene_rev: Mutex::new(None),
            last_op_chain_hash: Mutex::new([0u8; 32]),
            last_observed_host_scene_rev: AtomicU64::new(0),
            pending_save_op_id: Mutex::new(None),
            room_save_status: Mutex::new(None),
            inventory_spawn_batch: Mutex::new(InventorySpawnBatch::default()),
            soft_lease_hints: Mutex::new(
                crate::sync::soft_lease_hint::SoftLeaseHintTable::default(),
            ),
            last_world_seal: Mutex::new(None),
            presence_gen_rev: Mutex::new(None),
            pending_presence: Mutex::new(Default::default()),
            liveliness: Mutex::new(None),
            liveliness_prev: Mutex::new(None),
            world: WorldTable::new(),
            last_host_alive_at: Mutex::new(None),
            metrics: Arc::new(crate::metrics::ClientMetrics::default()),
            boot_timing: Arc::new(crate::boot_timing::BootTiming::start_now()),
            box_defs: PublishedArc::new(BoxDefs::default()),
            mesh_entity_id: AtomicU32::new(0),
            scene_meshes: Mutex::new(Vec::new()),
            asset_status: Mutex::new(None),
            pending_world_mesh: PublishedArc::new(PendingWorldMeshState::empty_shell()),
            pending_mesh_epoch: AtomicU64::new(0),
            remounted_blake3: Mutex::new(HashSet::new()),
            mesh_remount_tx: Mutex::new(None),
            remount_enqueued_static_uris: Mutex::new(HashSet::new()),
            texture_fetch_tx: Mutex::new(None),
            pending_textures: Mutex::new(super::texture_fetch::PendingTextureState::default()),
            remount_generation: AtomicU64::new(0),
            auth_work_epoch: AtomicU64::new(0),
            pre_connect_notice: Mutex::new(None),
            pre_connect_probe_gen: AtomicU64::new(0),
            boot_restore: crate::api::operator::BootRestoreGate::new(),
            assets_operator_gate: crate::api::operator::AssetsOperatorGate::new(),
            federated_asset_authorities: Mutex::new(Vec::new()),
            look: Mutex::new(CameraLook::default()),
            intent: Mutex::new(MoveIntent::default()),
            presentation: crate::surface::PresentationGate::default(),
            xr_auth_handoff: Mutex::new(None),
            ime_bridge: crate::surface::ImeBridge::default(),
            dash: Mutex::new(crate::system_ui::SharedDashStore::default()),
            inventory_peer_actions: Mutex::new(Vec::new()),
            grab_release_commits: Mutex::new(Vec::new()),
            last_intent_seq: AtomicU64::new(0),
            last_acked_intent_seq: AtomicU64::new(crate::scene::ACKED_INTENT_SEQ_UNSET),
            inventory_mirror: Mutex::new(crate::system_ui::InventoryMirror::default()),
            worlds_peer_actions: Mutex::new(Vec::new()),
            worlds_mirror: Mutex::new(crate::system_ui::WorldsMirror::default()),
            host_supervisor: Arc::new(crate::host_supervisor::HostSupervisor::default()),
            presence_peer_subs: Mutex::new(Vec::new()),
            presence_peer_sessions: Mutex::new(HashMap::new()),
            presence_peer_entities: Mutex::new(HashMap::new()),
            voice: crate::voice::control::VoiceRuntime::default(),
            epoch: crate::sync::epoch_view::EpochViewState::new(),
            owned_prediction: Mutex::new(crate::sync::owned_prediction::OwnedPrediction::new()),
            has_held_grab: AtomicBool::new(false),
            scale_mode: AtomicBool::new(false),
            user_scale_uniform: Mutex::new(1.0),
            pending_local: crate::sync::pending_local_ops::PendingLocalGate::new(),
            scene_store: alchemy_shared_sim::SceneStoreSnapshot::default(),
            pending_edits: Mutex::new(
                alchemy_client_core::pending_edits::PendingEditOverlay::default(),
            ),
            undo_stack: Mutex::new(alchemy_client_core::undo_stack::UndoStack::default()),
            undo_status: Mutex::new(None),
            undo_requests: Mutex::new(Vec::new()),
            duplicate_requests: Mutex::new(Vec::new()),
            spatial_lens_commands: Mutex::new(Vec::new()),
            context_radial_commands: Mutex::new(Vec::new()),
            pending_light_attach_ops: Mutex::new(HashSet::new()),
            pending_procedural_box_macro_ops: Mutex::new(HashMap::new()),
            pending_parent_create_ops: Mutex::new(HashMap::new()),
            pending_parent_reparent_ops: Mutex::new(HashMap::new()),
            pending_hierarchy_select: Mutex::new(None),
            formula_apply_commits: Mutex::new(Vec::new()),
            xr_formula_apply_commits: Mutex::new(Vec::new()),
            xr_text_apply_publish_results: Mutex::new(Vec::new()),
            #[cfg(feature = "ai-experimental")]
            ai_box_row_commits: Mutex::new(Vec::new()),
            volatile_visual_overrides: VolatileOverrideTable::new(),
            eye_pose_cache: Mutex::new(None),
            avatar_rig_clear_epoch: AtomicU64::new(0),
            local_xr_avatar_anchors: Mutex::new(None),
            avatar_wear: crate::avatar_wear::AvatarWearSharedState::new(),
        }
    }
}
