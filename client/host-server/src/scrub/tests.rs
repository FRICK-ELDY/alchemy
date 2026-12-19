use super::*;
use alchemy_protocol::scrub_dirty;

fn pose_at(x: f64, y: f64, z: f64) -> Pose {
    Pose {
        x,
        y,
        z,
        qx: 0.0,
        qy: 0.0,
        qz: 0.0,
        qw: 1.0,
        sx: 1.0,
        sy: 1.0,
        sz: 1.0,
        r: 1.0,
        g: 1.0,
        b: 1.0,
        a: 1.0,
        holder: 0,
    }
}

fn make_overlay(
    x: f64,
    y: f64,
    z: f64,
    dirty_mask: u32,
    scrub_seq: u64,
    session_pub: Vec<u8>,
    updated_at: Instant,
) -> ScrubOverlay {
    ScrubOverlay {
        x,
        y,
        z,
        qx: 0.0,
        qy: 0.0,
        qz: 0.0,
        qw: 1.0,
        sx: 1.0,
        sy: 1.0,
        sz: 1.0,
        dirty_mask,
        scrub_seq,
        session_pub,
        updated_at,
    }
}

#[test]
fn note_keeps_newer_seq_same_session() {
    let mut table = ScrubOverlayTable::default();
    let pub_bytes = vec![1u8; 32];
    table.note(
        10,
        make_overlay(
            1.0,
            2.0,
            3.0,
            scrub_dirty::X,
            2,
            pub_bytes.clone(),
            Instant::now(),
        ),
    );
    table.note(
        10,
        make_overlay(
            9.0,
            2.0,
            3.0,
            scrub_dirty::X,
            1,
            pub_bytes.clone(),
            Instant::now(),
        ),
    );
    assert_eq!(table.by_entity[&10].x, 1.0);
    table.note(
        10,
        make_overlay(5.0, 2.0, 3.0, scrub_dirty::X, 3, pub_bytes, Instant::now()),
    );
    assert_eq!(table.by_entity[&10].x, 5.0);
}

#[test]
fn apply_dirty_axes_only() {
    let mut pose = pose_at(0.0, 0.0, 0.0);
    let overlay = make_overlay(
        1.5,
        2.5,
        3.5,
        scrub_dirty::X | scrub_dirty::Z,
        1,
        vec![0; 32],
        Instant::now(),
    );
    apply_dirty_axes(&mut pose, &overlay);
    assert_eq!(pose.x, 1.5);
    assert_eq!(pose.y, 0.0);
    assert_eq!(pose.z, 3.5);
}

#[test]
fn apply_rot_and_scale_dirty_axes_normalizes_and_clamps() {
    let mut pose = pose_at(0.0, 0.0, 0.0);
    let mut overlay = make_overlay(
        0.0,
        0.0,
        0.0,
        scrub_dirty::ROT | scrub_dirty::SCALE_X | scrub_dirty::SCALE_Z,
        1,
        vec![0; 32],
        Instant::now(),
    );
    overlay.qx = 0.0;
    overlay.qy = 2.0;
    overlay.qz = 0.0;
    overlay.qw = 2.0;
    overlay.sx = 2.5;
    overlay.sy = 9.0; // not dirty
    overlay.sz = 500.0; // clamped to SCRUB_SCALE_MAX

    apply_dirty_axes(&mut pose, &overlay);
    let expected_q = std::f64::consts::FRAC_1_SQRT_2;
    assert!((pose.qy - expected_q).abs() < 1e-6);
    assert!((pose.qw - expected_q).abs() < 1e-6);
    assert_eq!(pose.sx, 2.5);
    assert_eq!(pose.sy, 1.0);
    assert_eq!(pose.sz, SCRUB_SCALE_MAX);
}

#[test]
fn accept_scrub_rejects_degenerate_rot_and_non_positive_scale() {
    let mut table = ScrubOverlayTable::default();
    let now = Instant::now();
    let bad_rot = InspectorPosScrub {
        entity_id: 5,
        dirty_mask: scrub_dirty::ROT,
        qx: 0.0,
        qy: 0.0,
        qz: 0.0,
        qw: 0.0,
        ..Default::default()
    };
    accept_scrub(&mut table, &bad_rot, now);
    assert!(table.by_entity.is_empty());

    let bad_scale = InspectorPosScrub {
        entity_id: 5,
        dirty_mask: scrub_dirty::SCALE_Y,
        sy: 0.0,
        ..Default::default()
    };
    accept_scrub(&mut table, &bad_scale, now);
    assert!(table.by_entity.is_empty());

    let ok = InspectorPosScrub {
        entity_id: 5,
        dirty_mask: scrub_dirty::ROT | scrub_dirty::SCALE_Y,
        qw: 1.0,
        sy: 2.0,
        ..Default::default()
    };
    accept_scrub(&mut table, &ok, now);
    assert_eq!(table.by_entity[&5].sy, 2.0);
}

#[test]
fn ttl_expires() {
    let mut table = ScrubOverlayTable::default();
    let old = Instant::now() - SCRUB_OVERLAY_TTL - Duration::from_millis(1);
    table.note(
        7,
        make_overlay(1.0, 0.0, 0.0, scrub_dirty::X, 1, vec![0; 32], old),
    );
    table.expire(Instant::now());
    assert!(table.by_entity.is_empty());
}

#[test]
fn clear_entity_removes_overlay() {
    let mut table = ScrubOverlayTable::default();
    table.note(
        3,
        make_overlay(
            1.0,
            0.0,
            0.0,
            scrub_dirty::X,
            1,
            vec![0; 32],
            Instant::now(),
        ),
    );
    table.clear_entity(3);
    assert!(table.by_entity.is_empty());
}

#[test]
fn apply_to_poses_drops_descendant_scrub_when_ancestor_is_grabbed() {
    use crate::sim::LocoMode;
    use alchemy_protocol::{SceneEntry, SCENE_FLAG_GRABBABLE, USER_ROOT_ENTITY_FIRST};
    let entries = vec![
        SceneEntry {
            entity_id: USER_ROOT_ENTITY_FIRST,
            ..Default::default()
        },
        SceneEntry {
            entity_id: 10,
            x: 0.0,
            y: 1.0,
            z: 0.0,
            half_extent: 0.5,
            flags: SCENE_FLAG_GRABBABLE,
            r: 1.0,
            g: 1.0,
            b: 1.0,
            a: 1.0,
            parent_entity_id: 0,
            ..Default::default()
        },
        SceneEntry {
            entity_id: 11,
            x: 1.0,
            y: 1.0,
            z: 0.0,
            half_extent: 0.25,
            flags: SCENE_FLAG_GRABBABLE,
            r: 1.0,
            g: 1.0,
            b: 1.0,
            a: 1.0,
            parent_entity_id: 10,
            ..Default::default()
        },
    ];
    let mut world = PhysicsWorld::from_entries(&entries, LocoMode::Noclip, 5.0);
    // Slot 0 grabs parent entity 10 -> child 11 is in a grabbed subtree.
    world.apply_grab(0, true, 10, (0.0, 1.0, 0.0));
    assert!(world.is_in_grabbed_subtree(10));
    assert!(world.is_in_grabbed_subtree(11));

    let mut table = ScrubOverlayTable::default();
    table.note(
        11,
        make_overlay(
            99.0,
            1.0,
            0.0,
            scrub_dirty::X,
            1,
            vec![0; 32],
            Instant::now(),
        ),
    );
    let mut poses = vec![(10, pose_at(0.0, 1.0, 0.0)), (11, pose_at(1.0, 1.0, 0.0))];
    table.apply_to_poses(Instant::now(), &world, &mut poses);
    // Descendant POS scrub must be discarded so parent Grab authority always wins.
    assert!((poses[1].1.x - 1.0).abs() < 1e-6);
    assert!(!table.by_entity.contains_key(&11));

    // Reverse direction: release parent, grab child 11 -> parent 10 POS scrub must also be dropped.
    world.apply_grab(0, false, 10, (0.0, 1.0, 0.0));
    world.apply_grab(0, true, 11, (1.0, 1.0, 0.0));
    assert!(world.is_grabbed_or_has_grabbed_relative(10));
    assert!(world.is_grabbed_or_has_grabbed_relative(11));
    table.note(
        10,
        make_overlay(
            77.0,
            1.0,
            0.0,
            scrub_dirty::X,
            2,
            vec![0; 32],
            Instant::now(),
        ),
    );
    table.apply_to_poses(Instant::now(), &world, &mut poses);
    assert!((poses[0].1.x - 0.0).abs() < 1e-6);
    assert!(!table.by_entity.contains_key(&10));
}

#[test]
fn scale_only_scrub_applies_while_grabbed() {
    use crate::sim::LocoMode;
    use alchemy_protocol::{SceneEntry, SCENE_FLAG_GRABBABLE, USER_ROOT_ENTITY_FIRST};
    let entries = vec![
        SceneEntry {
            entity_id: USER_ROOT_ENTITY_FIRST,
            ..Default::default()
        },
        SceneEntry {
            entity_id: 10,
            x: 0.0,
            y: 1.0,
            z: 0.0,
            half_extent: 0.5,
            flags: SCENE_FLAG_GRABBABLE,
            r: 1.0,
            g: 1.0,
            b: 1.0,
            a: 1.0,
            parent_entity_id: 0,
            ..Default::default()
        },
    ];
    let mut world = PhysicsWorld::from_entries(&entries, LocoMode::Noclip, 5.0);
    world.apply_grab(0, true, 10, (0.0, 1.0, 0.0));
    assert!(world.is_grabbed_or_has_grabbed_relative(10));

    let mut table = ScrubOverlayTable::default();
    let mut overlay = make_overlay(
        0.0,
        1.0,
        0.0,
        scrub_dirty::SCALE_X | scrub_dirty::SCALE_Y | scrub_dirty::SCALE_Z,
        1,
        vec![0; 32],
        Instant::now(),
    );
    overlay.sx = 2.5;
    overlay.sy = 2.5;
    overlay.sz = 2.5;
    table.note(10, overlay);
    let mut poses = vec![(10, pose_at(0.0, 1.0, 0.0))];
    table.apply_to_poses(Instant::now(), &world, &mut poses);
    assert!((poses[0].1.sx - 2.5).abs() < 1e-6);
    assert!((poses[0].1.x - 0.0).abs() < 1e-6);
    assert!(table.by_entity.contains_key(&10));
}
