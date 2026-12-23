//! Desktop UI & lifecycle wiring for Optional-Profile AI selection consent (s-998).
//!
//! # Guarantees
//! - Compiled only under `#[cfg(feature = "ai-experimental")]`.
//! - Never spawns or transmits during boot, Gateway Garden, out-of-room, or before explicit consent.
//! - Binds operator, world owner, and self-only private test room permissions strictly to
//!   independent trusted configuration (never copies active session values as expected values).
//! - Rejects imported external assets (`StaticMesh` in exclusive scope) even under owner's subtree.
//! - Synchronizes selection, scene mutations, and non-blocking transport events without stalling UI.
//!
//! # Non-guarantees
//! - Reading permission flags from untrusted world metadata, participant counts, or entity names.

use alchemy_shared_sim::scene_store::{EntityId, SceneStore};

use crate::ai_consent::{
    subject_scope_has_imported_asset, OperatorAiPermission, OwnerAiPermission, QuestionId,
    RoomExclusivity, SubjectProvenance, TrustedSessionContext,
};
use crate::system_ui::{DashTab, RoomSubTab};

use super::App;

impl App {
    /// Synchronizes trusted session context, selection, and non-blocking AI transport events.
    ///
    /// Skips environment reads and UI summary allocations on idle frames when the AI sub-tab
    /// is not visible and consent is OFF with no running child process.
    pub(in crate::surface::desktop) fn sync_ai_consent(&mut self) {
        let ai_tab_visible = self.ui.state.open
            && self.ui.state.tab == DashTab::Room
            && self.ui.state.room_sub_tab == RoomSubTab::Ai;
        if !ai_tab_visible
            && !self.ai_consent.user_consent().is_granted()
            && !self.ai_consent.is_in_flight()
            && !self.ai_consent.is_process_running()
        {
            return;
        }
        self.sync_ai_consent_now();
    }

    fn sync_ai_consent_now(&mut self) {
        let ctx = self.build_trusted_ai_context();
        let known_shared_room = ctx.room_id.as_deref().is_some_and(|active_rid| {
            self.ui.state.room.worlds_rooms.iter().any(|row| {
                row.room_id == active_rid && !row.visibility.eq_ignore_ascii_case("private")
            })
        });
        let (op_perm, owner_perm, room_excl) = read_trusted_ai_permissions(known_shared_room);
        self.ai_consent
            .update_trusted_context(ctx, op_perm, owner_perm, room_excl);

        let store = self.shared.scene_store.load();
        let selected = self.lens.state.selected_entity_id;
        let provenance = resolve_subject_provenance(&store, selected);
        self.ai_consent.update_selection(selected, provenance);

        let changed = self.ai_consent.poll_events(Some(&store));
        let summary = self.ai_consent.ui_summary();
        if changed || self.ui.state.ai_summary != summary {
            self.ui.state.ai_summary = summary;
            self.ui.rebuild();
        }
    }

    pub(in crate::surface::desktop) fn handle_ai_toggle_consent(&mut self) {
        self.sync_ai_consent_now();
        let next = !self.ai_consent.user_consent().is_granted();
        let _ = self.ai_consent.set_user_consent(next);
        self.ui.state.ai_summary = self.ai_consent.ui_summary();
        self.ui.rebuild();
    }

    pub(in crate::surface::desktop) fn handle_ai_preview(&mut self) {
        self.sync_ai_consent_now();
        let store = self.shared.scene_store.load();
        let _ = self
            .ai_consent
            .prepare_confirmation(&store, QuestionId::WhyBoxNotFalling);
        self.ui.state.ai_summary = self.ai_consent.ui_summary();
        self.ui.rebuild();
    }

    pub(in crate::surface::desktop) fn handle_ai_confirm_send(&mut self) {
        self.sync_ai_consent_now();
        let store = self.shared.scene_store.load();
        let _ = self.ai_consent.confirm_and_send(&store);
        self.ui.state.ai_summary = self.ai_consent.ui_summary();
        self.ui.rebuild();
    }

    pub(in crate::surface::desktop) fn on_ai_room_boundary(&mut self) {
        self.ai_consent.on_room_boundary();
        self.ui.state.ai_summary = self.ai_consent.ui_summary();
        self.ui.rebuild();
    }

    pub(in crate::surface::desktop) fn on_ai_member_or_operator_switch(&mut self) {
        self.ai_consent.on_operator_switch();
        self.ai_consent.on_member_switch();
        self.ui.state.ai_summary = self.ai_consent.ui_summary();
        self.ui.rebuild();
    }

    pub(in crate::surface::desktop) fn shutdown_ai_consent(&mut self) {
        self.ai_consent.shutdown();
        self.ui.state.ai_summary = self.ai_consent.ui_summary();
        self.ui.rebuild();
    }

    fn build_trusted_ai_context(&self) -> TrustedSessionContext {
        let operator_id = self
            .ui
            .state
            .connection
            .home_affiliation
            .confirmed_operator_id()
            .map(ToOwned::to_owned);
        let member_sub = self
            .shared
            .auth
            .lock()
            .ok()
            .and_then(|auth| auth.local_sub.clone());
        let world_url = {
            let url = self.shared.get_world_url();
            (!url.trim().is_empty()).then_some(url)
        };
        let room_id = {
            let id = self.shared.get_room_id();
            (!id.trim().is_empty()).then(|| id.to_string())
        };
        let in_garden = self
            .garden_handoff
            .allows_render(self.garden_visibility_input());
        let in_room = self.ui.state.room.worlds_in_room && !in_garden;

        TrustedSessionContext {
            operator_id,
            world_url,
            room_id,
            member_sub,
            in_room,
            in_garden,
        }
    }
}

fn non_empty_non_deny(raw: &str) -> Option<&str> {
    let t = raw.trim();
    if t.is_empty() || t.eq_ignore_ascii_case("deny") {
        None
    } else {
        Some(t)
    }
}

/// Reads trusted local test-environment permissions strictly from independent configuration.
///
/// Never copies active session context into expected values (prevents tautological matches).
/// Fails closed (`Unset` / `Denied` / `Unverifiable`) whenever any binding is absent or denied.
fn read_trusted_ai_permissions(
    known_shared_room: bool,
) -> (OperatorAiPermission, OwnerAiPermission, RoomExclusivity) {
    read_trusted_ai_permissions_from(|key| std::env::var(key).ok(), known_shared_room)
}

/// Pure testable parser for trusted local AI test permissions.
///
/// Never copies active session context into expected values (prevents tautological matches).
/// Fails closed (`Unset` / `Denied` / `Unverifiable` / `Shared`) whenever any binding is absent,
/// denied, or contradicted by a known non-private room visibility.
fn read_trusted_ai_permissions_from<F>(
    get_var: F,
    known_shared_room: bool,
) -> (OperatorAiPermission, OwnerAiPermission, RoomExclusivity)
where
    F: Fn(&str) -> Option<String>,
{
    let op_perm = match get_var("ALCHEMY_AI_OPERATOR_ALLOW_ID") {
        Some(raw) => {
            let trimmed = raw.trim();
            if trimmed.is_empty() {
                OperatorAiPermission::Unset
            } else if trimmed.eq_ignore_ascii_case("deny") {
                OperatorAiPermission::Denied
            } else {
                OperatorAiPermission::Allowed {
                    operator_id: trimmed.to_string(),
                }
            }
        }
        None => OperatorAiPermission::Unset,
    };

    let owner_op = get_var("ALCHEMY_AI_OWNER_ALLOW_OPERATOR_ID");
    let owner_world = get_var("ALCHEMY_AI_OWNER_ALLOW_WORLD_URL");
    let owner_room = get_var("ALCHEMY_AI_OWNER_ALLOW_ROOM_ID");
    let owner_sub = get_var("ALCHEMY_AI_OWNER_ALLOW_SUB");

    let any_owner_deny = [&owner_op, &owner_world, &owner_room, &owner_sub]
        .iter()
        .any(|v| {
            v.as_deref()
                .is_some_and(|s| s.trim().eq_ignore_ascii_case("deny"))
        });

    let owner_perm = if any_owner_deny {
        OwnerAiPermission::Denied
    } else {
        match (
            owner_op.as_deref().and_then(non_empty_non_deny),
            owner_world.as_deref().and_then(non_empty_non_deny),
            owner_room.as_deref().and_then(non_empty_non_deny),
            owner_sub.as_deref().and_then(non_empty_non_deny),
        ) {
            (Some(op), Some(world), Some(room), Some(sub)) => OwnerAiPermission::Allowed {
                operator_id: op.to_string(),
                world_url: world.to_string(),
                room_id: room.to_string(),
                owner_sub: sub.to_string(),
            },
            _ => OwnerAiPermission::Unset,
        }
    };

    let room_excl = if known_shared_room {
        RoomExclusivity::Shared
    } else {
        match (
            get_var("ALCHEMY_AI_SELF_ONLY_TEST_ROOM").as_deref(),
            owner_world.as_deref().and_then(non_empty_non_deny),
            owner_room.as_deref().and_then(non_empty_non_deny),
            owner_sub.as_deref().and_then(non_empty_non_deny),
        ) {
            (Some(flag), Some(world), Some(room), Some(sub)) if flag.trim() == "1" => {
                RoomExclusivity::SelfOnlyPrivate {
                    world_url: world.to_string(),
                    room_id: room.to_string(),
                    owner_sub: sub.to_string(),
                    trusted_test_room: true,
                }
            }
            _ => RoomExclusivity::Unverifiable,
        }
    };

    (op_perm, owner_perm, room_excl)
}

fn resolve_subject_provenance(store: &SceneStore, selected: Option<EntityId>) -> SubjectProvenance {
    let Some(eid) = selected else {
        return SubjectProvenance::Unknown;
    };
    if !store.is_live(eid) {
        return SubjectProvenance::Unknown;
    }
    if subject_scope_has_imported_asset(store, eid) {
        return SubjectProvenance::ImportedAsset;
    }
    match store.effective_edit_scope_owner(eid) {
        Ok(Some(owner_sub)) => SubjectProvenance::SelfCreatedTestBox {
            creator_sub: owner_sub.to_string(),
        },
        Ok(None) | Err(_) => SubjectProvenance::Unknown,
    }
}

#[cfg(test)]
mod tests {
    use std::collections::HashMap;

    use alchemy_protocol::edit_field_id;
    use alchemy_shared_sim::scene_store::{ComponentKind, CrdtOp, OpTimestamp, PropValue};

    use super::*;

    #[test]
    fn trusted_ai_permissions_fail_closed_and_respect_known_shared_room() {
        let empty = HashMap::<&str, &str>::new();
        let (op, owner, room) =
            read_trusted_ai_permissions_from(|k| empty.get(k).map(|v| (*v).to_string()), false);
        assert_eq!(op, OperatorAiPermission::Unset);
        assert_eq!(owner, OwnerAiPermission::Unset);
        assert_eq!(room, RoomExclusivity::Unverifiable);

        let deny_map = HashMap::from([
            ("ALCHEMY_AI_OPERATOR_ALLOW_ID", "deny"),
            ("ALCHEMY_AI_OWNER_ALLOW_OPERATOR_ID", "op-1"),
            ("ALCHEMY_AI_OWNER_ALLOW_WORLD_URL", "https://w.test"),
            ("ALCHEMY_AI_OWNER_ALLOW_ROOM_ID", "r-1"),
            ("ALCHEMY_AI_OWNER_ALLOW_SUB", "DENY"),
            ("ALCHEMY_AI_SELF_ONLY_TEST_ROOM", "1"),
        ]);
        let (op, owner, room) =
            read_trusted_ai_permissions_from(|k| deny_map.get(k).map(|v| (*v).to_string()), false);
        assert_eq!(op, OperatorAiPermission::Denied);
        assert_eq!(owner, OwnerAiPermission::Denied);
        assert_eq!(room, RoomExclusivity::Unverifiable);

        let allow_map = HashMap::from([
            ("ALCHEMY_AI_OPERATOR_ALLOW_ID", "op-1"),
            ("ALCHEMY_AI_OWNER_ALLOW_OPERATOR_ID", "op-1"),
            ("ALCHEMY_AI_OWNER_ALLOW_WORLD_URL", "https://w.test"),
            ("ALCHEMY_AI_OWNER_ALLOW_ROOM_ID", "r-1"),
            ("ALCHEMY_AI_OWNER_ALLOW_SUB", "sub-1"),
            ("ALCHEMY_AI_SELF_ONLY_TEST_ROOM", "1"),
        ]);
        let (op, owner, room) =
            read_trusted_ai_permissions_from(|k| allow_map.get(k).map(|v| (*v).to_string()), false);
        assert_eq!(
            op,
            OperatorAiPermission::Allowed {
                operator_id: "op-1".into()
            }
        );
        assert!(matches!(owner, OwnerAiPermission::Allowed { .. }));
        assert!(matches!(
            room,
            RoomExclusivity::SelfOnlyPrivate {
                trusted_test_room: true,
                ..
            }
        ));

        // Known non-private room visibility forces `Shared` even when env flag is 1.
        let (_, _, shared_room) =
            read_trusted_ai_permissions_from(|k| allow_map.get(k).map(|v| (*v).to_string()), true);
        assert_eq!(shared_room, RoomExclusivity::Shared);
    }

    #[test]
    fn resolve_subject_provenance_rejects_imported_and_unknown_owner() {
        let mut store = SceneStore::new();
        let ts = |l| OpTimestamp {
            lamport: l,
            actor_id: 1,
        };
        let _ = store.apply(CrdtOp::SpawnNode {
            ts: ts(1),
            node: 1,
            parent: None,
        });
        assert_eq!(
            resolve_subject_provenance(&store, Some(1)),
            SubjectProvenance::Unknown
        );

        let _ = store.apply(CrdtOp::SetProperty {
            ts: ts(2),
            node: 1,
            prop_key: edit_field_id::EDIT_SCOPE_OWNER_SUB,
            value: PropValue::Bytes(b"sub-1".to_vec()),
        });
        assert_eq!(
            resolve_subject_provenance(&store, Some(1)),
            SubjectProvenance::SelfCreatedTestBox {
                creator_sub: "sub-1".into()
            }
        );

        let _ = store.apply(CrdtOp::AttachComponent {
            ts: ts(3),
            component_id: 10,
            owner: 1,
            kind: ComponentKind::StaticMesh,
        });
        assert_eq!(
            resolve_subject_provenance(&store, Some(1)),
            SubjectProvenance::ImportedAsset
        );
    }
}
