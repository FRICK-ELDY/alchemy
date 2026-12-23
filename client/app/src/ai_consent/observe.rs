//! Minimal box observation and frozen pre-send confirmation snapshot (s-998).
//!
//! # Guarantees
//! - Extracts only the allowed enum summary (`shape`, `collider`, `rigid_body`) from
//!   [`SceneStore`] following existing physics rules (`entity_rigid_body_view` /
//!   `entity_collider_asset_view` / `entity_projected_draw_mesh`).
//! - Distinguishes `None` from `Unknown` when parent chains are truncated, cyclic,
//!   or contain non-live ancestors.
//! - Never reads or includes entity names, parent names, sibling slots, asset URIs,
//!   operator/member/room IDs, credentials, chat, or audio.
//! - Both the pre-send confirmation display and the wire request payload are derived
//!   from the exact same [`ApprovedExplainPayload`] inside [`PendingConfirmationSnapshot`].
//!
//! # Non-guarantees
//! - Free-form questions or observation of non-box shapes.

use std::collections::HashSet;

use alchemy_shared_sim::scene_store::{
    entity_collider_asset_view, entity_object_root_collider_view, entity_projected_draw_mesh,
    entity_rigid_body_view, ComponentKind, EntityId, MeshAssetView, SceneStore, MAX_PARENT_HOPS,
};

use super::controller::ConsentEpochs;

/// Fixed prompt identifiers supported by `ai-server` (no free-form text).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum QuestionId {
    WhyBoxNotFalling,
    SlowMockExplain,
}

impl QuestionId {
    /// Wire enum string expected by `ai-server`.
    #[inline]
    pub const fn as_wire_str(self) -> &'static str {
        match self {
            Self::WhyBoxNotFalling => "why_box_not_falling",
            Self::SlowMockExplain => "slow_mock_explain",
        }
    }

    /// Human-readable label shown in the pre-send confirmation UI.
    #[inline]
    pub const fn display_label(self) -> &'static str {
        match self {
            Self::WhyBoxNotFalling => "Why is this box not falling?",
            Self::SlowMockExplain => "Why is this box not falling? (slow mock)",
        }
    }
}

/// Allowed observed shape enum (`box` only in s-998).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ObservedShape {
    Box,
}

impl ObservedShape {
    #[inline]
    pub const fn as_wire_str(self) -> &'static str {
        match self {
            Self::Box => "box",
        }
    }

    #[inline]
    pub const fn display_label(self) -> &'static str {
        match self {
            Self::Box => "box",
        }
    }
}

/// Observed Collider presence (`none` and `unknown` are strictly distinct).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ObservedCollider {
    Present,
    None,
    Unknown,
}

impl ObservedCollider {
    #[inline]
    pub const fn as_wire_str(self) -> &'static str {
        match self {
            Self::Present => "present",
            Self::None => "none",
            Self::Unknown => "unknown",
        }
    }

    #[inline]
    pub const fn display_label(self) -> &'static str {
        match self {
            Self::Present => "present",
            Self::None => "none",
            Self::Unknown => "unknown",
        }
    }
}

/// Observed effective `RigidBody` scope (`self`, `parent`, `none`, or `unknown`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ObservedRigidBodyScope {
    Self_,
    Parent,
    None,
    Unknown,
}

impl ObservedRigidBodyScope {
    #[inline]
    pub const fn as_wire_str(self) -> &'static str {
        match self {
            Self::Self_ => "self",
            Self::Parent => "parent",
            Self::None => "none",
            Self::Unknown => "unknown",
        }
    }

    #[inline]
    pub const fn display_label(self) -> &'static str {
        match self {
            Self::Self_ => "self",
            Self::Parent => "parent",
            Self::None => "none",
            Self::Unknown => "unknown",
        }
    }
}

/// Minimal sanitized observation of a selected test box.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ObservedBoxSubject {
    pub shape: ObservedShape,
    pub collider: ObservedCollider,
    pub rigid_body: ObservedRigidBodyScope,
}

/// Single source of truth shared between confirmation UI display and Mock transmission.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ApprovedExplainPayload {
    pub question_id: QuestionId,
    pub subject: ObservedBoxSubject,
}

/// Subject version fingerprint used to detect any mutation of the selected box or its
/// enclosing scope / ancestor chain after confirmation or send (independent of unrelated slots).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct SubjectVersion {
    pub scope_digest: [u8; 32],
    pub observed: ObservedBoxSubject,
}

/// Frozen snapshot created when the user previews what will be sent to the local Mock.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct PendingConfirmationSnapshot {
    pub entity_id: EntityId,
    pub subject_version: SubjectVersion,
    pub epochs: ConsentEpochs,
    pub payload: ApprovedExplainPayload,
}

impl PendingConfirmationSnapshot {
    /// Produces the exact human-readable preview lines from the frozen [`ApprovedExplainPayload`].
    pub fn preview_lines(&self) -> Vec<String> {
        vec![
            "Destination: Local Mock (same device)".to_string(),
            format!("Question: {}", self.payload.question_id.display_label()),
            format!("Shape: {}", self.payload.subject.shape.display_label()),
            format!(
                "Collider: {}",
                self.payload.subject.collider.display_label()
            ),
            format!(
                "RigidBody scope: {}",
                self.payload.subject.rigid_body.display_label()
            ),
        ]
    }
}

/// Errors when observing a selected entity as a test box.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum BoxObserveError {
    EntityNotLive,
    NotABox,
}

impl BoxObserveError {
    pub const fn summary_label(self) -> &'static str {
        match self {
            Self::EntityNotLive => "Selected entity is no longer live",
            Self::NotABox => "Selected entity is not an observable Box",
        }
    }
}

/// Checks whether `entity_id` has an observable box mesh (via resolved `MeshRenderer` or
/// an enabled `BoxMesh` component in itself or its exclusive scope descendants).
///
/// Stops descending at nested `RigidBody` or `ObjectRoot` boundaries so a non-box parent
/// cannot be misclassified as a box by an unrelated child object. Never inspects entity names.
fn has_observable_box_shape(store: &SceneStore, entity_id: EntityId) -> bool {
    if matches!(
        entity_projected_draw_mesh(store, entity_id),
        Some(MeshAssetView::Box { .. })
    ) {
        return true;
    }
    if entity_has_enabled_box_mesh(store, entity_id) {
        return true;
    }
    let is_rb_scope = entity_rigid_body_view(store, entity_id).is_some();
    let mut stack = vec![entity_id];
    let mut visited = HashSet::new();
    visited.insert(entity_id);
    let mut steps = 0usize;
    while let Some(cur) = stack.pop() {
        if steps >= 64 {
            break;
        }
        steps += 1;
        for &child in store.children_of(Some(cur)) {
            if !store.is_live(child) || !visited.insert(child) {
                continue;
            }
            // Cut traversal at nested RigidBody or ObjectRoot boundaries (same rule as shared-sim).
            if entity_rigid_body_view(store, child).is_some() {
                continue;
            }
            if !is_rb_scope && entity_has_enabled_kind(store, child, ComponentKind::ObjectRoot) {
                continue;
            }
            if matches!(
                entity_projected_draw_mesh(store, child),
                Some(MeshAssetView::Box { .. })
            ) || entity_has_enabled_box_mesh(store, child)
            {
                return true;
            }
            stack.push(child);
        }
    }
    false
}

fn entity_has_enabled_kind(store: &SceneStore, entity_id: EntityId, kind: ComponentKind) -> bool {
    store
        .entity_components(entity_id)
        .any(|c| c.attached && c.enabled && c.kind == kind)
}

fn entity_has_enabled_box_mesh(store: &SceneStore, entity_id: EntityId) -> bool {
    entity_has_enabled_kind(store, entity_id, ComponentKind::BoxMesh)
}

/// Returns true if `entity_id`, its enclosing object/rigid-body scope (ancestors/siblings
/// within the same scope), or any live descendant in its exclusive scope attaches a `StaticMesh`.
///
/// Fails closed (returns `true`) whenever hop or traversal limits are exceeded so oversized
/// imported asset hierarchies can never slip through as self-created test boxes.
pub fn subject_scope_has_imported_asset(store: &SceneStore, entity_id: EntityId) -> bool {
    if entity_id == 0 || !store.is_live(entity_id) {
        return true;
    }
    let has_static_mesh = |eid: EntityId| {
        store
            .entity_components(eid)
            .any(|c| c.attached && c.kind == ComponentKind::StaticMesh)
    };
    if has_static_mesh(entity_id) {
        return true;
    }

    // Walk up to the enclosing ObjectRoot/RigidBody scope root (if any) so a child box
    // inside an imported StaticMesh scope is also rejected fail-closed.
    let mut scope_root = entity_id;
    let mut cur = entity_id;
    let mut ancestor_visited = HashSet::new();
    ancestor_visited.insert(cur);
    let mut reached_root_or_boundary = false;
    for _ in 0..=MAX_PARENT_HOPS {
        if cur != entity_id && has_static_mesh(cur) {
            return true;
        }
        if cur != entity_id
            && (entity_rigid_body_view(store, cur).is_some()
                || entity_has_enabled_kind(store, cur, ComponentKind::ObjectRoot))
        {
            scope_root = cur;
            reached_root_or_boundary = true;
            break;
        }
        match store.parent(cur) {
            None => {
                reached_root_or_boundary = true;
                break;
            }
            Some(parent) => {
                if !store.is_live(parent) || !ancestor_visited.insert(parent) {
                    return true;
                }
                cur = parent;
            }
        }
    }
    if !reached_root_or_boundary {
        return true;
    }

    let root_is_rb_scope = entity_rigid_body_view(store, scope_root).is_some();
    let mut stack = vec![scope_root];
    let mut visited = HashSet::new();
    visited.insert(scope_root);
    let mut steps = 0usize;
    while let Some(node) = stack.pop() {
        if steps >= 64 {
            // Fail closed: unable to verify absence of StaticMesh within bounded traversal.
            return true;
        }
        steps += 1;
        if has_static_mesh(node) {
            return true;
        }
        for &child in store.children_of(Some(node)) {
            if !store.is_live(child) || !visited.insert(child) {
                continue;
            }
            if entity_rigid_body_view(store, child).is_some() {
                continue;
            }
            if !root_is_rb_scope && entity_has_enabled_kind(store, child, ComponentKind::ObjectRoot)
            {
                continue;
            }
            if has_static_mesh(child) {
                return true;
            }
            stack.push(child);
        }
    }
    false
}

/// Observes effective `RigidBody` scope following `shared-sim` ancestor rules while
/// distinguishing `None` (clean root reached) from `Unknown` (non-live parent / cycle / hop cap).
fn observe_rigid_body_scope(store: &SceneStore, entity_id: EntityId) -> ObservedRigidBodyScope {
    if entity_rigid_body_view(store, entity_id).is_some() {
        return ObservedRigidBodyScope::Self_;
    }

    let mut visited = HashSet::new();
    visited.insert(entity_id);
    let mut cur = entity_id;

    for _ in 0..=MAX_PARENT_HOPS {
        match store.parent(cur) {
            None | Some(0) => return ObservedRigidBodyScope::None,
            Some(parent_id) => {
                if !store.is_live(parent_id) || !visited.insert(parent_id) {
                    return ObservedRigidBodyScope::Unknown;
                }
                if entity_rigid_body_view(store, parent_id).is_some() {
                    return ObservedRigidBodyScope::Parent;
                }
                cur = parent_id;
            }
        }
    }

    // Reached MAX_PARENT_HOPS without reaching root or finding a RigidBody.
    ObservedRigidBodyScope::Unknown
}

/// Observes whether an enabled valid Collider exists for `entity_id`, returning `Unknown`
/// if the ancestor chain needed to resolve the enclosing scope is incomplete or cyclic.
fn observe_collider(
    store: &SceneStore,
    entity_id: EntityId,
    rigid_body_scope: ObservedRigidBodyScope,
) -> ObservedCollider {
    if entity_collider_asset_view(store, entity_id).is_some()
        || entity_object_root_collider_view(store, entity_id).is_some()
    {
        return ObservedCollider::Present;
    }
    if rigid_body_scope == ObservedRigidBodyScope::Unknown {
        return ObservedCollider::Unknown;
    }
    ObservedCollider::None
}

/// Extracts a sanitized [`ObservedBoxSubject`] for `entity_id` from `store`.
pub fn observe_selected_box(
    store: &SceneStore,
    entity_id: EntityId,
) -> Result<ObservedBoxSubject, BoxObserveError> {
    if entity_id == 0 || !store.is_live(entity_id) {
        return Err(BoxObserveError::EntityNotLive);
    }
    if !has_observable_box_shape(store, entity_id) {
        return Err(BoxObserveError::NotABox);
    }

    let rigid_body = observe_rigid_body_scope(store, entity_id);
    let collider = observe_collider(store, entity_id, rigid_body);

    Ok(ObservedBoxSubject {
        shape: ObservedShape::Box,
        collider,
        rigid_body,
    })
}

/// Builds a [`SubjectVersion`] scoped to `entity_id`, its exclusive descendants, and its
/// ancestor chain so unrelated scene mutations do not cause spurious invalidation.
pub fn current_subject_version(
    store: &SceneStore,
    entity_id: EntityId,
    observed: ObservedBoxSubject,
) -> SubjectVersion {
    let mut hasher = blake3::Hasher::new();
    hasher.update(&entity_id.to_le_bytes());

    // Hash ancestor chain (entity IDs + component attachment/enabled/kind summary).
    let mut visited = HashSet::new();
    let mut cur = Some(entity_id);
    for _ in 0..=MAX_PARENT_HOPS {
        let Some(eid) = cur else {
            break;
        };
        if !visited.insert(eid) {
            hasher.update(b"cycle");
            break;
        }
        hash_entity_components(store, eid, &mut hasher);
        cur = store.parent(eid).filter(|&p| p != 0 && store.is_live(p));
    }

    // Hash exclusive descendants (cut at nested RigidBody / ObjectRoot).
    let is_rb_scope = entity_rigid_body_view(store, entity_id).is_some();
    let mut stack = vec![entity_id];
    let mut desc_visited = HashSet::new();
    desc_visited.insert(entity_id);
    let mut steps = 0usize;
    while let Some(node) = stack.pop() {
        if steps >= 64 {
            break;
        }
        steps += 1;
        for &child in store.children_of(Some(node)) {
            if !store.is_live(child) || !desc_visited.insert(child) {
                continue;
            }
            if entity_rigid_body_view(store, child).is_some() {
                continue;
            }
            if !is_rb_scope && entity_has_enabled_kind(store, child, ComponentKind::ObjectRoot) {
                continue;
            }
            hash_entity_components(store, child, &mut hasher);
            stack.push(child);
        }
    }

    SubjectVersion {
        scope_digest: *hasher.finalize().as_bytes(),
        observed,
    }
}

fn hash_entity_components(store: &SceneStore, eid: EntityId, hasher: &mut blake3::Hasher) {
    hasher.update(&eid.to_le_bytes());
    hasher.update(&[u8::from(store.is_live(eid))]);
    if let Some(p) = store.parent(eid) {
        hasher.update(&p.to_le_bytes());
    } else {
        hasher.update(&0u32.to_le_bytes());
    }
    let mut comps: Vec<_> = store
        .entity_components(eid)
        .map(|c| (c.id, c.kind as u32, c.attached, c.enabled))
        .collect();
    comps.sort_unstable_by_key(|c| c.0);
    for (cid, kind, attached, enabled) in comps {
        hasher.update(&cid.to_le_bytes());
        hasher.update(&kind.to_le_bytes());
        hasher.update(&[u8::from(attached), u8::from(enabled)]);
    }
}
