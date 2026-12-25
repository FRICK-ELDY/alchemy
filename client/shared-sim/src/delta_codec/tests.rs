use super::*;
use crate::sim_arena::SimFace;

fn quat_dot(a: (f32, f32, f32, f32), b: (f32, f32, f32, f32)) -> f32 {
    a.0 * b.0 + a.1 * b.1 + a.2 * b.2 + a.3 * b.3
}

fn quat_pose_error(a: (f32, f32, f32, f32), b: (f32, f32, f32, f32)) -> f32 {
    1.0 - quat_dot(a, b).abs().min(1.0)
}

#[test]
fn smallest_three_roundtrip() {
    let samples = [
        (0.0, 0.0, 0.0, 1.0),
        (1.0, 0.0, 0.0, 0.0),
        (0.0, 1.0, 0.0, 0.0),
        (0.0, 0.0, 1.0, 0.0),
        (0.5, 0.5, 0.5, 0.5),
        (0.18257418, 0.36514837, 0.5477226, 0.73029673),
        (-0.3, 0.4, -0.5, 0.7),
    ];
    for (qx, qy, qz, qw) in samples {
        let packed = pack_quaternion_smallest_three(qx, qy, qz, qw);
        let unpacked = unpack_quaternion_smallest_three(packed);
        let mut n = (qx, qy, qz, qw);
        let len = (n.0 * n.0 + n.1 * n.1 + n.2 * n.2 + n.3 * n.3).sqrt();
        n = (n.0 / len, n.1 / len, n.2 / len, n.3 / len);
        assert!(
            quat_pose_error(n, unpacked) < 2e-3,
            "pose error too large for ({qx},{qy},{qz},{qw}) -> {unpacked:?}"
        );
    }
}

#[test]
fn quat_negation_same_pose() {
    let q = (0.18257418, 0.36514837, 0.5477226, 0.73029673);
    let nq = (-q.0, -q.1, -q.2, -q.3);
    let p = pack_quaternion_smallest_three(q.0, q.1, q.2, q.3);
    let pn = pack_quaternion_smallest_three(nq.0, nq.1, nq.2, nq.3);
    assert_eq!(p, pn, "q and -q must pack identically");
    let u = unpack_quaternion_smallest_three(p);
    assert!(quat_pose_error(q, u) < 2e-3);
    assert!(quat_pose_error(nq, u) < 2e-3);
}

#[test]
fn dirty_survives_skipped_net_tick() {
    let mut face = SimFace::with_slots(8);
    face.set_pos(3, 1.0, 2.0, 3.0);

    let mut acc = WireDirtyAccumulator::new(8);
    acc.absorb_slots(&[3]);
    // Skipped net tick: no new dirty, OR keeps prior.
    acc.absorb_slots(&[]);

    let mut out = Vec::new();
    extract_dirty_records_from_face_into(
        &face,
        |s| s == 3,
        |s| if s == 3 { 42 } else { 0 },
        acc.words(),
        &mut out,
    );
    assert_eq!(out.len(), 1);
    assert_eq!(out[0].entity_id, 42);
    assert_eq!(out[0].local_hint, 3);
    assert_eq!(out[0].pos_xyz, [1.0, 2.0, 3.0]);

    acc.clear_after_publish();
    extract_dirty_records_from_face_into(&face, |s| s == 3, |_| 42, acc.words(), &mut out);
    assert!(out.is_empty());
}

#[test]
fn detach_bits_preserves_post_pack_redirty() {
    let mut acc = WireDirtyAccumulator::new(8);
    acc.absorb_slots(&[3]);
    let inflight = vec![1u64 << 3];
    acc.detach_bits(&inflight);
    assert_eq!(acc.words().first().copied().unwrap_or(0) & (1 << 3), 0);

    // Re-dirty after pack must survive a late success.
    acc.absorb_slots(&[3]);
    assert_ne!(acc.words().first().copied().unwrap_or(0) & (1 << 3), 0);

    // Failure path: restore of old inflight must OR, not wipe re-dirty.
    acc.restore_bits(&inflight);
    assert_ne!(acc.words().first().copied().unwrap_or(0) & (1 << 3), 0);
}

#[test]
fn clear_slot_drops_stale_dirty() {
    let mut face = SimFace::with_slots(16);
    face.set_pos(7, 9.0, 0.0, 0.0);
    face.set_pos(1, 0.0, 5.0, 0.0);

    let mut acc = WireDirtyAccumulator::new(16);
    acc.absorb_slots(&[7]);
    acc.clear_slot(7);
    acc.absorb_slots(&[1]);

    let mut out = Vec::new();
    extract_dirty_records_from_face_into(
        &face,
        |_| true,
        |s| if s == 1 { 100 } else { 999 },
        acc.words(),
        &mut out,
    );
    assert_eq!(out.len(), 1);
    assert_eq!(out[0].entity_id, 100);
    assert_eq!(out[0].local_hint, 1);
}

#[test]
fn extract_skips_inactive_even_if_dirty_acc() {
    let mut face = SimFace::with_slots(4);
    face.set_pos(0, 1.0, 0.0, 0.0);
    face.set_pos(1, 2.0, 0.0, 0.0);

    let mut acc = WireDirtyAccumulator::new(4);
    acc.absorb_slots(&[0, 1]);

    let mut out = Vec::new();
    extract_dirty_records_from_face_into(&face, |s| s == 0, |s| 10 + s, acc.words(), &mut out);
    assert_eq!(out.len(), 1);
    assert_eq!(out[0].entity_id, 10);
}

#[test]
fn extract_reuses_out_buffer_and_grows_above_64() {
    let mut face = SimFace::with_slots(130);
    face.set_pos(129, 4.0, 5.0, 6.0);

    let mut acc = WireDirtyAccumulator::new(4);
    acc.absorb_slots(&[129]);

    let mut out = Vec::with_capacity(8);
    extract_dirty_records_from_face_into(&face, |_| true, |s| s + 1, acc.words(), &mut out);
    assert_eq!(out.len(), 1);
    assert_eq!(out[0].local_hint, 129);
    assert_eq!(out[0].entity_id, 130);
    assert_eq!(out[0].pos_xyz, [4.0, 5.0, 6.0]);

    let cap = out.capacity();
    acc.clear_after_publish();
    extract_dirty_records_from_face_into(&face, |_| true, |s| s + 1, acc.words(), &mut out);
    assert!(out.is_empty());
    assert!(out.capacity() >= cap);
}

#[test]
fn extract_preserves_f64_world_precision_with_far_cell_origin() {
    let mut face = SimFace::with_slots(2);
    let far_origin = [1_000_000_000.0_f64, 0.0, -500_000_000.0_f64];
    face.set_cell_origin(far_origin);
    let target = [far_origin[0] + 0.125, 1.5, far_origin[2] - 0.25];
    face.set_world_pos_f64(0, target);

    let mut acc = WireDirtyAccumulator::new(2);
    acc.absorb_slots(&[0]);

    let mut out = Vec::new();
    extract_dirty_records_from_face_into(&face, |_| true, |_| 42, acc.words(), &mut out);
    assert_eq!(out.len(), 1);
    assert!((out[0].pos_xyz[0] - target[0]).abs() < 1e-6);
    assert!((out[0].pos_xyz[1] - target[1]).abs() < 1e-6);
    assert!((out[0].pos_xyz[2] - target[2]).abs() < 1e-6);
}
