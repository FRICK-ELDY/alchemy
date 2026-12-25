//! Prefab `StaticMesh` / `Texture2D` / `AvatarRoot` `alch://` URI provenance and `SpawnTicket` pre-flight helpers (s-814 / s-1042 / s-1102 / s-1148).
//!
//! Guarantees:
//! - Rejects malformed `alch://` URIs with `edit_reject::PAYLOAD`.
//! - Rejects unknown `blake3` digests not already present in the room (for `AvatarRoot`, strictly
//!   scoped to `AvatarRoot`s owned by `editor_sub` so another user's avatar blob cannot be hijacked)
//!   or covered by a mesh child / matching `SpawnTicket` payload (`typ`, `aud`, unexpired `exp`,
//!   `room_id`, `sub == editor_sub` for `AvatarRoot`, `blake3s`) with `edit_reject::AUTH`.
//! - Caps `pending_asset_tickets` growth at [`MAX_PENDING_ASSET_TICKETS`] (`edit_reject::PAYLOAD`).
//! - Returns deduplicated lowercase 64-hex digests for standalone `Texture2D` / `AvatarRoot` blobs
//!   that require forwarding `spawn_ticket` via Room Save `asset_tickets`.
//!
//! Non-guarantees:
//! - Cryptographic signature, participant, or single-use replay verification of `SpawnTicket`
//!   (enforced fail-closed on `world-server` `World.SpawnTicket` during Room Save; forged tickets
//!   are rejected with HTTP 403 at Save time).

use alchemy_protocol::edit_reject;
use alchemy_shared_sim::PropValue;
use std::collections::HashMap;
use std::time::{SystemTime, UNIX_EPOCH};

/// Maximum number of distinct unsaved standalone asset tickets held in `LiveEditLedger` (s-1102).
pub(super) const MAX_PENDING_ASSET_TICKETS: usize = 128;

const SPAWN_TICKET_TYP: &str = "spawn_ticket";
const SPAWN_TICKET_AUD: &str = "alchemy-world-spawn";

fn now_unix_secs() -> Option<u64> {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .ok()
        .map(|d| d.as_secs())
}

/// Lightweight pre-flight check on a `SpawnTicket` JWT payload for standalone `Texture2D` blobs (s-1102).
///
/// Authoritative cryptographic signature, participant, and single-use replay verification
/// happens fail-closed on `world-server` (`World.SpawnTicket`) during Room Save. This helper
/// rejects obviously unrelated/missing/expired/wrong-typ/wrong-aud/wrong-room/wrong-blake3
/// tickets at live SpawnPrefab time.
pub(super) fn spawn_ticket_claims_cover_blake3(
    ticket: &str,
    room_id: &str,
    blake3_hex: &str,
) -> bool {
    spawn_ticket_claims_cover_blake3_for_sub(ticket, room_id, None, blake3_hex)
}

pub(super) fn spawn_ticket_claims_cover_blake3_for_sub(
    ticket: &str,
    room_id: &str,
    required_sub: Option<&str>,
    blake3_hex: &str,
) -> bool {
    use base64::Engine as _;
    if ticket.is_empty() || ticket.len() > alchemy_protocol::decode_limits::MAX_JWT_STRING_BYTES {
        return false;
    }
    let mut parts = ticket.split('.');
    let (Some(header), Some(payload), Some(sig), None) =
        (parts.next(), parts.next(), parts.next(), parts.next())
    else {
        return false;
    };
    if header.is_empty() || payload.is_empty() || sig.is_empty() {
        return false;
    }
    let Ok(decoded) = base64::engine::general_purpose::URL_SAFE_NO_PAD.decode(payload) else {
        return false;
    };
    let Ok(val) = serde_json::from_slice::<serde_json::Value>(&decoded) else {
        return false;
    };
    if val.get("typ").and_then(serde_json::Value::as_str) != Some(SPAWN_TICKET_TYP) {
        return false;
    }
    if val.get("aud").and_then(serde_json::Value::as_str) != Some(SPAWN_TICKET_AUD) {
        return false;
    }
    let Some(exp) = val.get("exp").and_then(serde_json::Value::as_u64) else {
        return false;
    };
    let Some(now) = now_unix_secs() else {
        return false;
    };
    if exp <= now {
        return false;
    }
    if val.get("room_id").and_then(serde_json::Value::as_str) != Some(room_id) {
        return false;
    }
    if let Some(sub) = required_sub {
        if sub.is_empty() || val.get("sub").and_then(serde_json::Value::as_str) != Some(sub) {
            return false;
        }
    }
    val.get("blake3s")
        .and_then(serde_json::Value::as_array)
        .is_some_and(|list| {
            list.iter()
                .filter_map(serde_json::Value::as_str)
                .any(|entry| entry.eq_ignore_ascii_case(blake3_hex))
        })
}

/// Validate `StaticMesh` / `Texture2D` / `AvatarRoot` `alch://` URIs embedded in a `SpawnPrefab`
/// (s-814 / s-1042 / s-1102 / s-1148).
///
/// Returns deduplicated lowercase 64-hex `blake3` digests for standalone `Texture2D` / `AvatarRoot`
/// blobs that require forwarding `p.spawn_ticket` in Room Save `asset_tickets`.
#[allow(clippy::too_many_arguments)]
pub(super) fn validate_prefab_asset_uris(
    components: &[alchemy_shared_sim::PrefabComponent],
    mesh_children: &[(u32, String, alchemy_shared_sim::PrefabNodeTrs)],
    store: &alchemy_shared_sim::SceneStore,
    existing_pending_tickets: &HashMap<String, String>,
    room_id: &str,
    editor_sub: &str,
    spawn_ticket: &str,
) -> std::result::Result<Vec<String>, u32> {
    let mut standalone_textures = Vec::new();
    let mut new_ticket_slots = 0usize;
    for comp in components {
        let (expected_uri_field, allow_standalone_ticket, is_avatar_root) = match comp.kind {
            alchemy_shared_sim::ComponentKind::StaticMesh => (
                alchemy_protocol::edit_field_id::STATIC_MESH_ASSET_URI,
                false,
                false,
            ),
            alchemy_shared_sim::ComponentKind::Texture2D => (
                alchemy_protocol::edit_field_id::TEXTURE_2D_ASSET_URI,
                true,
                false,
            ),
            alchemy_shared_sim::ComponentKind::AvatarRoot => (
                alchemy_protocol::edit_field_id::AVATAR_ASSET_URI,
                true,
                true,
            ),
            _ => continue,
        };
        for (prop_key, value) in &comp.props {
            if *prop_key != expected_uri_field {
                continue;
            }
            let PropValue::Bytes(raw) = value else {
                return Err(edit_reject::PAYLOAD);
            };
            let Ok(uri) = core::str::from_utf8(raw.as_slice()) else {
                return Err(edit_reject::PAYLOAD);
            };
            match alchemy_protocol::parse_asset_uri(uri) {
                Ok(alchemy_protocol::AssetUriRef::Empty) => {}
                Ok(alchemy_protocol::AssetUriRef::Blob { blake3_hex, .. }) => {
                    let covered_by_mesh_child = mesh_children
                        .iter()
                        .any(|(_, b, _)| b.eq_ignore_ascii_case(blake3_hex));
                    // s-1148: `AvatarRoot` must NOT treat another user's avatar blob in the room
                    // as already owned; only the editor's own live `AvatarRoot` blobs qualify.
                    // Even when a matching `mesh_children` entry is present, `AvatarRoot` still
                    // requires `sub == editor_sub` in `spawn_ticket` so another participant's
                    // ticket cannot bypass owner binding.
                    let already_owned_or_present = if is_avatar_root {
                        super::acl::owned_avatar_root_contains_blake3(store, editor_sub, blake3_hex)
                    } else {
                        alchemy_shared_sim::scene_contains_blob_blake3(store, blake3_hex)
                    };
                    if already_owned_or_present || (!is_avatar_root && covered_by_mesh_child) {
                        continue;
                    }
                    let ticket_ok = if is_avatar_root {
                        spawn_ticket_claims_cover_blake3_for_sub(
                            spawn_ticket,
                            room_id,
                            Some(editor_sub),
                            blake3_hex,
                        )
                    } else {
                        spawn_ticket_claims_cover_blake3(spawn_ticket, room_id, blake3_hex)
                    };
                    if allow_standalone_ticket && ticket_ok {
                        if covered_by_mesh_child {
                            continue;
                        }
                        let lower = blake3_hex.to_ascii_lowercase();
                        if !standalone_textures.contains(&lower) {
                            if !existing_pending_tickets.contains_key(&lower) {
                                new_ticket_slots += 1;
                                if existing_pending_tickets.len() + new_ticket_slots
                                    > MAX_PENDING_ASSET_TICKETS
                                {
                                    return Err(edit_reject::PAYLOAD);
                                }
                            }
                            standalone_textures.push(lower);
                        }
                    } else {
                        return Err(edit_reject::AUTH);
                    }
                }
                Err(_) => return Err(edit_reject::PAYLOAD),
            }
        }
    }
    Ok(standalone_textures)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::edit::commit::ReadyEdit;
    use crate::edit::prefab::apply_spawn_prefab;
    use crate::edit::save;
    use crate::live_edit::{new_shared_live_edit, ReadyLiveEdit};
    use crate::room_token::{RoomScene, SharedHostHttpAuth};
    use alchemy_protocol::edit_op::Op;
    use alchemy_protocol::wire_crypto::generate_signing_key;
    use alchemy_protocol::{edit_field_id, EditOp, EditProposal};
    use alchemy_shared_sim::ComponentKind;
    use std::sync::{Arc, RwLock};

    const SEEDED_HEX: &str = "1111111111111111111111111111111111111111111111111111111111111111";
    const FOREIGN_HEX: &str = "ffffffffffffffffffffffffffffffffffffffffffffffffffffffffffffffff";

    fn make_proposal(seq: u64, op: Op) -> EditProposal {
        EditProposal {
            control_seq: seq,
            ops: vec![EditOp { op: Some(op) }],
            ..Default::default()
        }
    }

    fn make_test_spawn_ticket(
        room_id: &str,
        blake3s: &[&str],
        typ: &str,
        aud: &str,
        exp: u64,
    ) -> String {
        use base64::Engine as _;
        let h =
            base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(r#"{"alg":"RS256","kid":"k"}"#);
        let body = serde_json::json!({
            "typ": typ,
            "aud": aud,
            "exp": exp,
            "room_id": room_id,
            "blake3s": blake3s,
        });
        let p =
            base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(body.to_string().as_bytes());
        format!("{h}.{p}.sig")
    }

    #[test]
    fn standalone_texture_2d_prefab_ticket_records_and_clears_on_save() {
        let pop_key = generate_signing_key();
        let http_auth = SharedHostHttpAuth::new("host".into(), pop_key.clone(), "sub".into());
        let live = new_shared_live_edit();
        let tex_uri = format!("alch:///blob/{FOREIGN_HEX}");
        {
            let Ok(mut led) = live.lock() else {
                panic!("ledger lock poisoned");
            };
            assert!(led.note_spawn_with_parent(300, 0, 0, [1.0, 1.0, 1.0, 1.0], SEEDED_HEX.into()));
        }
        let shared_scene = Arc::new(RwLock::new(RoomScene {
            revision: 1,
            entries: vec![],
            components: vec![],
            owner_sub: None,
            locomotion: None,
            entry_meta: Default::default(),
        }));
        let actor = 11u64;
        let future_exp = now_unix_secs().unwrap_or(0) + 300;

        let mk_prefab = |ticket: String| {
            let mut src = alchemy_shared_sim::SceneStore::new();
            let ts = alchemy_shared_sim::OpTimestamp::new(1, 1);
            assert!(src
                .apply(alchemy_shared_sim::CrdtOp::SpawnNode {
                    node: 10,
                    parent: None,
                    ts
                })
                .is_success());
            assert!(src
                .apply(alchemy_shared_sim::CrdtOp::AttachComponent {
                    owner: 10,
                    component_id: 100,
                    kind: ComponentKind::Texture2D,
                    ts,
                })
                .is_success());
            assert!(src
                .apply(alchemy_shared_sim::CrdtOp::SetComponentProperty {
                    component_id: 100,
                    prop_key: edit_field_id::TEXTURE_2D_ASSET_URI,
                    value: PropValue::Bytes(tex_uri.as_bytes().to_vec()),
                    ts,
                })
                .is_success());
            let poses = std::collections::HashMap::from([(
                10u32,
                alchemy_shared_sim::PrefabNodeTrs::default(),
            )]);
            let Some(doc) = alchemy_shared_sim::export_subtree_prefab_document(&src, 10, |e| {
                poses.get(&e).copied()
            }) else {
                panic!("export Texture2D prefab doc");
            };
            doc.to_edit_spawn_prefab(0, [0.0, 0.0, 0.0], ticket)
        };

        // Wrong-room / wrong-typ / wrong-aud / expired tickets reject with AUTH.
        for (seq, bad_ticket) in [
            (
                1u64,
                make_test_spawn_ticket(
                    "other-room",
                    &[FOREIGN_HEX],
                    SPAWN_TICKET_TYP,
                    SPAWN_TICKET_AUD,
                    future_exp,
                ),
            ),
            (
                2u64,
                make_test_spawn_ticket(
                    "local",
                    &[FOREIGN_HEX],
                    "place_read",
                    SPAWN_TICKET_AUD,
                    future_exp,
                ),
            ),
            (
                3u64,
                make_test_spawn_ticket(
                    "local",
                    &[FOREIGN_HEX],
                    SPAWN_TICKET_TYP,
                    "wrong-aud",
                    future_exp,
                ),
            ),
            (
                4u64,
                make_test_spawn_ticket(
                    "local",
                    &[FOREIGN_HEX],
                    SPAWN_TICKET_TYP,
                    SPAWN_TICKET_AUD,
                    1,
                ),
            ),
        ] {
            let sp = mk_prefab(bad_ticket);
            let p_bad = make_proposal(seq, Op::SpawnPrefab(sp.clone()));
            let Ok((Some(rej), None)) = apply_spawn_prefab(
                &p_bad,
                sp,
                "local",
                "http://127.0.0.1:9",
                "tok",
                &pop_key,
                &http_auth,
                &shared_scene,
                &live,
                actor,
            ) else {
                panic!("expected AUTH reject for invalid ticket seq={seq}");
            };
            assert!(!rej.accepted && rej.reject_reason == edit_reject::AUTH);
        }

        // Matching ticket accepts, records pending_asset_tickets, forwards in Save patches, and clears.
        let valid_ticket = make_test_spawn_ticket(
            "local",
            &[FOREIGN_HEX],
            SPAWN_TICKET_TYP,
            SPAWN_TICKET_AUD,
            future_exp,
        );
        let ok_sp = mk_prefab(valid_ticket.clone());
        let p_ok = make_proposal(5, Op::SpawnPrefab(ok_sp.clone()));
        let Ok((None, Some(ReadyEdit::Live(ReadyLiveEdit::SpawnPrefab { .. })))) =
            apply_spawn_prefab(
                &p_ok,
                ok_sp,
                "local",
                "http://127.0.0.1:9",
                "tok",
                &pop_key,
                &http_auth,
                &shared_scene,
                &live,
                actor,
            )
        else {
            panic!("expected ReadyLiveEdit::SpawnPrefab for ticketed standalone Texture2D");
        };

        let Ok(mut led) = live.lock() else {
            panic!("ledger lock poisoned");
        };
        assert_eq!(
            led.pending_asset_tickets.get(FOREIGN_HEX),
            Some(&valid_ticket)
        );
        // Attach Texture2D referencing FOREIGN_HEX on canonical entity 300 so Save exports it.
        assert!(led
            .apply_attach_component(300, 3899, ComponentKind::Texture2D)
            .is_success());
        assert!(led
            .apply_set_component_field(
                3899,
                edit_field_id::TEXTURE_2D_ASSET_URI,
                PropValue::Bytes(tex_uri.as_bytes().to_vec()),
            )
            .is_success());
        let scene = RoomScene {
            revision: 1,
            entries: vec![],
            components: vec![],
            owner_sub: None,
            locomotion: None,
            entry_meta: Default::default(),
        };
        let patches =
            save::save_patches_from_ledger(&led, &scene, &std::collections::HashMap::new());
        assert_eq!(patches.asset_tickets.len(), 1);
        assert_eq!(patches.asset_tickets[0].blake3, FOREIGN_HEX);
        assert_eq!(patches.asset_tickets[0].spawn_ticket, valid_ticket);

        led.clear_save_pending_matching(&patches, &[]);
        assert!(led.pending_asset_tickets.is_empty());
    }
}
