//! Local preview, validation, and atomic `EditSpawnPrefab` construction for the s-1002 red 3-box row proposal.
//!
//! # Guarantees
//! - Accepts only the fixed closed contract: `proposal_id == "red_box_row_three"`, `shape == "box"`,
//!   `color == "red"`, `count == 3`, and finite `spacing_m` within `0.60..=2.50` meters.
//! - Rejects unknown fields, non-finite coordinates/spacing, out-of-range spacing, and any arbitrary
//!   ID / URI / code / edit-op payloads fail-closed.
//! - Computes the 3 box world placements locally from the user-chosen [`BoxRowAnchor`] and derives
//!   both the local 3D preview mesh and the single atomic [`alchemy_protocol::EditSpawnPrefab`]
//!   from the **same** [`ValidatedBoxRowPlan`].
//! - Strictly separates local preview, submitted proposal (`SubmittedAwaitingHost`), host-confirmed
//!   commit (`Confirmed`), host rejection (`Rejected`), and unknown outcome (`OutcomeUnknownNeedsSync`).
//!
//! # Non-guarantees
//! - Direct world mutation by AI, arbitrary asset/code/Formula generation, automatic retry on
//!   unknown host response, cross-proposal batch Undo, or automatic Save.

mod prefab;

pub use prefab::{
    build_box_row_preview_gizmo_mesh, build_box_row_spawn_prefab, encode_propose_box_row_request,
};
pub(super) use prefab::{decode_backend_metadata, decode_propose_box_row_result};

use super::controller::ConsentEpochs;
use super::wire::ExplanationBackend;

/// Fixed count of boxes in the s-1002 proposal.
pub const BOX_ROW_COUNT: usize = 3;
/// Standard half-extent of each proposed box (0.50 m cube).
pub const BOX_ROW_HALF_EXTENT_M: f32 = 0.25;
/// Standard full size of each proposed box (`BoxMesh` / `BoxCollider`).
pub const BOX_ROW_SIZE_M: [f32; 3] = [0.50, 0.50, 0.50];
/// Minimum allowed center-to-center spacing (meters; prevents overlap of 0.50 m boxes).
pub const MIN_BOX_ROW_SPACING_M: f64 = 0.60;
/// Maximum allowed center-to-center spacing (meters).
pub const MAX_BOX_ROW_SPACING_M: f64 = 2.50;
/// Maximum absolute coordinate allowed for a user-chosen anchor (meters).
pub const MAX_BOX_ROW_ANCHOR_COORD_M: f64 = 10_000.0;
/// Canonical red albedo RGBA shared by preview and spawned standard boxes.
pub const BOX_ROW_COLOR_RED: [f32; 4] = [0.85, 0.14, 0.14, 1.0];

/// Fixed local entity IDs inside the single atomic `EditSpawnPrefab`.
pub const LOCAL_EID_ROW_ROOT: u32 = 1;
pub const LOCAL_EID_BOX_1: u32 = 2;
pub const LOCAL_EID_BOX_2: u32 = 3;
pub const LOCAL_EID_BOX_3: u32 = 4;

/// Fixed prompt identifier for box-row placement consultation (no free-form text or coordinates).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum BoxRowProposalId {
    RedBoxRowThree,
}

impl BoxRowProposalId {
    /// Wire enum string expected by `ai-server`.
    #[inline]
    pub const fn as_wire_str(self) -> &'static str {
        match self {
            Self::RedBoxRowThree => "red_box_row_three",
        }
    }

    /// Human-readable label shown in the pre-send confirmation UI.
    #[inline]
    pub const fn display_label(self) -> &'static str {
        match self {
            Self::RedBoxRowThree => "Propose a row of 3 red boxes",
        }
    }

    /// Parses a wire `proposal_id` strictly against the closed allowlist for responses.
    pub fn parse_response_id(raw: &str) -> Result<Self, &'static str> {
        match raw {
            "red_box_row_three" => Ok(Self::RedBoxRowThree),
            _ => Err("unknown or disallowed proposal_id"),
        }
    }
}

/// Client-local anchor point chosen by the user (never transmitted to `ai-server`).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct BoxRowAnchor {
    pub position: [f64; 3],
}

impl BoxRowAnchor {
    /// Validates and constructs a finite in-bounds anchor point.
    pub fn new(position: [f64; 3]) -> Result<Self, &'static str> {
        if !position
            .iter()
            .all(|v| v.is_finite() && v.abs() <= MAX_BOX_ROW_ANCHOR_COORD_M)
        {
            return Err("anchor coordinates must be finite and within bounds");
        }
        Ok(Self { position })
    }
}

/// Strictly validated box-row specification returned by `ai-server`.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ValidatedBoxRowSpec {
    pub proposal_id: BoxRowProposalId,
    pub spacing_m: f64,
}

impl ValidatedBoxRowSpec {
    /// Validates shape/color/count/spacing fail-closed.
    pub fn validate(
        proposal_id_raw: &str,
        shape: &str,
        color: &str,
        count: u32,
        spacing_m: f64,
    ) -> Result<Self, &'static str> {
        let proposal_id = BoxRowProposalId::parse_response_id(proposal_id_raw)?;
        if shape != "box" {
            return Err("disallowed shape (expected box)");
        }
        if color != "red" {
            return Err("disallowed color (expected red)");
        }
        if count != BOX_ROW_COUNT as u32 {
            return Err("disallowed box count (expected 3)");
        }
        if !spacing_m.is_finite()
            || !(MIN_BOX_ROW_SPACING_M..=MAX_BOX_ROW_SPACING_M).contains(&spacing_m)
        {
            return Err("spacing_m must be finite and within 0.60..=2.50 m");
        }
        Ok(Self {
            proposal_id,
            spacing_m,
        })
    }
}

/// Single box placement computed locally from the user's anchor and validated spacing.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ComputedBoxPlacement {
    pub local_entity_id: u32,
    pub name: &'static str,
    pub world_pos: [f64; 3],
    pub relative_offset: [f64; 3],
    pub half_extent: f32,
    pub color_rgba: [f32; 4],
}

/// Single source of truth shared between local 3D preview and post-approval `EditSpawnPrefab`.
#[derive(Clone, Debug, PartialEq)]
pub struct ValidatedBoxRowPlan {
    pub plan_id: u64,
    pub anchor: BoxRowAnchor,
    pub spec: ValidatedBoxRowSpec,
    pub placements: [ComputedBoxPlacement; BOX_ROW_COUNT],
}

impl ValidatedBoxRowPlan {
    /// Deterministically computes 3 red box placements along the X axis centered on `anchor`.
    pub fn compute(
        plan_id: u64,
        anchor: BoxRowAnchor,
        spec: ValidatedBoxRowSpec,
    ) -> Result<Self, &'static str> {
        let [ax, ay, az] = anchor.position;
        let s = spec.spacing_m;
        let offsets = [[-s, 0.0, 0.0], [0.0, 0.0, 0.0], [s, 0.0, 0.0]];
        let local_ids = [LOCAL_EID_BOX_1, LOCAL_EID_BOX_2, LOCAL_EID_BOX_3];
        let names = ["red_box_1", "red_box_2", "red_box_3"];

        let mut placements = [ComputedBoxPlacement {
            local_entity_id: LOCAL_EID_BOX_1,
            name: "red_box_1",
            world_pos: [0.0; 3],
            relative_offset: [0.0; 3],
            half_extent: BOX_ROW_HALF_EXTENT_M,
            color_rgba: BOX_ROW_COLOR_RED,
        }; BOX_ROW_COUNT];

        for i in 0..BOX_ROW_COUNT {
            let rel = offsets[i];
            let world = [ax + rel[0], ay + rel[1], az + rel[2]];
            if !world.iter().all(|v| v.is_finite()) {
                return Err("computed box world position is non-finite");
            }
            placements[i] = ComputedBoxPlacement {
                local_entity_id: local_ids[i],
                name: names[i],
                world_pos: world,
                relative_offset: rel,
                half_extent: BOX_ROW_HALF_EXTENT_M,
                color_rgba: BOX_ROW_COLOR_RED,
            };
        }

        Ok(Self {
            plan_id,
            anchor,
            spec,
            placements,
        })
    }

    /// Human-readable local preview summary lines (shown before explicit approval).
    pub fn preview_lines(&self, backend: &ExplanationBackend) -> Vec<String> {
        let [ax, ay, az] = self.anchor.position;
        let mut lines = vec![
            format!("Proposal source: {}", backend.display_label()),
            format!(
                "Spec: 3 red boxes, spacing {:.2} m (local preview only — not applied)",
                self.spec.spacing_m
            ),
            format!("Anchor (local): ({ax:.2}, {ay:.2}, {az:.2})"),
        ];
        for p in &self.placements {
            lines.push(format!(
                "  - {}: ({:.2}, {:.2}, {:.2}) [rel ({:+.2}, {:+.2}, {:+.2})]",
                p.name,
                p.world_pos[0],
                p.world_pos[1],
                p.world_pos[2],
                p.relative_offset[0],
                p.relative_offset[1],
                p.relative_offset[2]
            ));
        }
        lines
    }
}

/// Frozen pre-send confirmation snapshot for a box-row consultation request.
///
/// Only `proposal_id` is ever transmitted; `anchor` and epochs remain strictly client-local.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct PendingBoxRowRequestSnapshot {
    pub proposal_id: BoxRowProposalId,
    pub anchor: BoxRowAnchor,
    pub base_scene_rev: u64,
    pub epochs: ConsentEpochs,
}

impl PendingBoxRowRequestSnapshot {
    /// Human-readable pre-send confirmation lines matching the exact wire payload.
    pub fn preview_lines(&self) -> Vec<String> {
        let [ax, ay, az] = self.anchor.position;
        vec![
            "Destination: Local AI server (same device, proposal only)".to_string(),
            format!("Request: {}", self.proposal_id.display_label()),
            "Sent fields: proposal_id=red_box_row_three only (anchor & room stay local)"
                .to_string(),
            format!("Local anchor (not sent): ({ax:.2}, {ay:.2}, {az:.2})"),
        ]
    }
}

/// Local preview awaiting explicit user approval or discard.
#[derive(Clone, Debug, PartialEq)]
pub struct PendingBoxRowPreview {
    pub plan: ValidatedBoxRowPlan,
    pub backend: ExplanationBackend,
    pub base_scene_rev: u64,
    pub epochs: ConsentEpochs,
    pub consumed: bool,
}

/// Lifecycle state separating local preview, submitted proposal, and host-confirmed outcome.
#[derive(Clone, Debug, PartialEq, Default)]
pub enum BoxRowProposalState {
    #[default]
    Idle,
    /// Previewing locally (zero shared scene / collider / Undo / Save mutations).
    Previewing(PendingBoxRowPreview),
    /// Signed `EditSpawnPrefab` sent via normal user edit path; awaiting host `EditCommit`.
    SubmittedAwaitingHost {
        op_id: u64,
        plan_id: u64,
        room_epoch: u64,
        base_scene_rev: u64,
        submitted_at: std::time::Instant,
        plan: ValidatedBoxRowPlan,
    },
    /// Host accepted the `EditSpawnPrefab` commit.
    Confirmed {
        op_id: u64,
        root_entity_id: u32,
        box_entity_ids: [u32; BOX_ROW_COUNT],
        scene_rev: u64,
    },
    /// Host rejected the `EditSpawnPrefab` commit (no partial boxes remain).
    Rejected { op_id: u64, reject_reason: u32 },
    /// Host response outcome is unknown; never auto-retried, sync required before deciding.
    OutcomeUnknownNeedsSync {
        op_id: u64,
        plan_id: u64,
        room_epoch: u64,
    },
}
