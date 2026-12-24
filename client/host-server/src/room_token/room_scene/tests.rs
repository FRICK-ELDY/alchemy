use super::*;
use std::sync::{Arc, RwLock};

fn scene(revision: u64, owner_sub: Option<&str>) -> RoomScene {
    RoomScene {
        revision,
        entries: vec![],
        locomotion: None,
        owner_sub: owner_sub.map(str::to_string),
        components: vec![],
        entry_meta: Default::default(),
    }
}

#[test]
fn install_preserves_owner_sub_when_incoming_omits() {
    let shared = Arc::new(RwLock::new(scene(1, Some("owner-a"))));
    assert!(install_shared_scene_if_newer(&shared, scene(2, None)).unwrap());
    assert_eq!(shared.read().unwrap().owner_sub.as_deref(), Some("owner-a"));
}

#[test]
fn install_rejects_blank_owner_sub_overwrite() {
    let shared = Arc::new(RwLock::new(scene(1, Some("owner-a"))));
    assert!(install_shared_scene_if_newer(&shared, scene(2, Some("  "))).unwrap());
    assert_eq!(
        shared.read().unwrap().owner_sub.as_deref(),
        Some("owner-a"),
        "blank owner_sub must not wipe prior value"
    );
    assert!(install_shared_scene_if_newer(&shared, scene(3, Some(""))).unwrap());
    assert_eq!(shared.read().unwrap().owner_sub.as_deref(), Some("owner-a"));
}

#[test]
fn install_keeps_prior_owner_sub_even_if_incoming_differs() {
    let shared = Arc::new(RwLock::new(scene(1, Some("owner-a"))));
    assert!(install_shared_scene_if_newer(&shared, scene(2, Some("polluted"))).unwrap());
    assert_eq!(
        shared.read().unwrap().owner_sub.as_deref(),
        Some("owner-a"),
        "mutation / polluted owner_sub must not overwrite GET-seeded value"
    );
}

#[test]
fn install_adopts_incoming_owner_only_when_shared_empty() {
    let shared = Arc::new(RwLock::new(scene(1, None)));
    assert!(install_shared_scene_if_newer(&shared, scene(2, Some("owner-a"))).unwrap());
    assert_eq!(shared.read().unwrap().owner_sub.as_deref(), Some("owner-a"));
}

#[test]
fn install_ignores_stale_revision() {
    let shared = Arc::new(RwLock::new(scene(5, Some("owner-a"))));
    assert!(!install_shared_scene_if_newer(&shared, scene(5, Some("owner-b"))).unwrap());
    assert!(!install_shared_scene_if_newer(&shared, scene(4, Some("owner-b"))).unwrap());
    assert_eq!(shared.read().unwrap().owner_sub.as_deref(), Some("owner-a"));
    assert_eq!(shared.read().unwrap().revision, 5);
}
