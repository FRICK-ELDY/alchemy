use std::collections::{HashMap, HashSet};
use std::sync::Arc;
use std::time::Instant;

use alchemy_shared_sim::bridge::EpochFaces;
use alchemy_shared_sim::spatial::SceneBounds;
use alchemy_shared_sim::tape::{EpochSheet, ReadinessMask, WorldTransformf64};
use alchemy_shared_sim::topology::FlatTopology;

use super::display::{build_display_frame, build_display_frame_with_alpha, EpochViewState};
use super::gpu::{
    aligned_row_ids, fill_entity_pack_index, lerp_gpu_rows, pack_aligned_gpu_faces, pack_gpu_rows,
    GpuEpochRow, INTERPOLATE_WGSL, PACK_INDEX_MODEL_OVERRIDE,
};
use super::hierarchy::{
    clear_hierarchy_collapsed_rows, format_xray_panel, hierarchy_panel_rows,
    hierarchy_visible_rows, scrub_hierarchy_collapsed, sync_topology_flat_roots,
    xray_structure_key, HierarchyRowView,
};

#[test]
fn hierarchy_collapse_skips_subtree() {
    let topo = FlatTopology::from_parents(vec![u32::MAX, 0, 1, 0]).unwrap();
    let mut collapsed = HashSet::new();
    collapsed.insert(1);
    let vis = hierarchy_visible_rows(&topo, &collapsed, 0, 16);
    // 0, then 1 (collapsed → skip 2), then 3
    assert_eq!(vis, vec![0, 1, 3]);
}

#[test]
fn sync_topology_flat_roots_matches_sheet_len() {
    let state = EpochViewState::new();
    {
        let mut mirror = state.mirror.lock().unwrap();
        let mut entities = HashMap::new();
        entities.insert(10, crate::sync::epoch_mirror::KinematicPose::default());
        entities.insert(11, crate::sync::epoch_mirror::KinematicPose::default());
        mirror.ingest_world(&state.snapshots, &state.arena_snapshots, &entities, 1);
    }
    sync_topology_flat_roots(&state);
    let topo = state.topology.lock().unwrap();
    let curr = state.snapshots.load_curr();
    assert_eq!(topo.parent_of.len(), curr.len());
    assert!(topo.parent_of.iter().all(|&p| p == u32::MAX));
    assert_eq!(topo.euler_order.len(), curr.len());
}

#[test]
fn hierarchy_panel_skips_tombstone_and_formats() {
    let state = EpochViewState::new();
    {
        let mut live = EpochSheet::with_capacity(2);
        let a = live.alloc_row();
        let b = live.alloc_row();
        live.owner_scope[a.row_id as usize] = 42;
        live.set_transform(a.row_id, WorldTransformf64::identity_at([1.0, 2.0, 3.0]))
            .unwrap();
        live.tombstone(b).unwrap();
        state
            .snapshots
            .publish_arcs(Arc::new(live.clone()), Arc::new(live), 1);
    }
    sync_topology_flat_roots(&state);
    let rows = hierarchy_panel_rows(&state, 0, 8);
    assert_eq!(rows.len(), 1);
    assert_eq!(rows[0].row_id, 0);
    assert_eq!(rows[0].entity_id, 42);
    let label = rows[0].label();
    assert!(label.contains("eid 42"));
    assert!(
        !label.contains("1.00"),
        "pose must stay out of hierarchy label"
    );
}

#[test]
fn hierarchy_row_eq_is_structure_fields_only() {
    let a = HierarchyRowView {
        row_id: 1,
        depth: 0,
        entity_id: 9,
        collapsed: false,
        has_children: false,
    };
    let mut b = a.clone();
    assert_eq!(a, b);
    b.collapsed = true;
    assert_ne!(a, b);
    b.collapsed = false;
    b.entity_id = 10;
    assert_ne!(a, b);
    // label() is derived — not a stored field that could sneak into Eq
    assert!(!a.label().contains('('));
}

#[test]
fn scrub_hierarchy_collapsed_drops_tombstoned_rows() {
    let state = EpochViewState::new();
    {
        let mut live = EpochSheet::with_capacity(2);
        let a = live.alloc_row();
        let b = live.alloc_row();
        live.tombstone(b).unwrap();
        state
            .snapshots
            .publish_arcs(Arc::new(live.clone()), Arc::new(live), 1);
        let _ = a;
    }
    {
        let mut c = state.hierarchy_collapsed.lock().unwrap();
        c.insert(0);
        c.insert(1);
    }
    scrub_hierarchy_collapsed(&state);
    let c = state.hierarchy_collapsed.lock().unwrap();
    assert!(c.contains(&0));
    assert!(!c.contains(&1));
}

#[test]
fn clear_hierarchy_collapsed_on_freelist_reuse_path() {
    let state = EpochViewState::new();
    state.hierarchy_collapsed.lock().unwrap().insert(0);
    // Simulate tombstone then alloc reuse of row 0.
    clear_hierarchy_collapsed_rows(&state, &[0]);
    assert!(state.hierarchy_collapsed.lock().unwrap().is_empty());
    state.hierarchy_collapsed.lock().unwrap().insert(0);
    // Fresh alloc of same id must also clear.
    clear_hierarchy_collapsed_rows(&state, &[0]);
    assert!(
        !state.hierarchy_collapsed.lock().unwrap().contains(&0),
        "freelist reuse must not revive stale collapse"
    );
}

#[test]
fn xray_structure_key_ignores_pose_motion() {
    let mut curr = EpochSheet::with_capacity(1);
    let h = curr.alloc_row();
    curr.set_transform(h.row_id, WorldTransformf64::identity_at([1.0, 2.0, 3.0]))
        .unwrap();
    curr.readiness[0] = ReadinessMask(ReadinessMask::ALLOCATED | ReadinessMask::COLLIDER);
    let topo = FlatTopology::from_parents(vec![u32::MAX]).unwrap();
    let key_a = xray_structure_key(0, &curr, &topo);
    curr.set_transform(h.row_id, WorldTransformf64::identity_at([9.0, 8.0, 7.0]))
        .unwrap();
    let key_b = xray_structure_key(0, &curr, &topo);
    assert_eq!(key_a, key_b);
    assert!(key_a.valid);
}

#[test]
fn xray_formats_mask_and_morton() {
    let mut curr = EpochSheet::with_capacity(1);
    let h = curr.alloc_row();
    curr.set_transform(h.row_id, WorldTransformf64::identity_at([1.0, 2.0, 3.0]))
        .unwrap();
    curr.readiness[0] = ReadinessMask(ReadinessMask::ALLOCATED | ReadinessMask::COLLIDER);
    let prev = curr.clone();
    let topo = FlatTopology::from_parents(vec![u32::MAX]).unwrap();
    let text = format_xray_panel(0, &prev, &curr, &topo, SceneBounds::default());
    assert!(text.contains("X-Ray row 0"));
    assert!(text.contains("morton"));
    assert!(text.contains("curr (1.000,2.000,3.000)"));
}

#[test]
fn pack_gpu_rows_skips_tombstone() {
    let mut sheet = EpochSheet::with_capacity(2);
    let a = sheet.alloc_row();
    let b = sheet.alloc_row();
    sheet.tombstone(b).unwrap();
    let rows = pack_gpu_rows(&sheet, false);
    assert_eq!(rows.len(), 1);
    assert_eq!(rows[0].row_id, a.row_id);
}

#[test]
fn aligned_faces_share_row_ids_even_if_dirty_sets_differ() {
    let mut prev = EpochSheet::with_capacity(3);
    let mut curr = EpochSheet::with_capacity(3);
    let a = prev.alloc_row();
    let b = prev.alloc_row();
    let _ = curr.alloc_row();
    let _ = curr.alloc_row();
    prev.clear_dirty();
    curr.clear_dirty();
    prev.mark_dirty(a.row_id);
    curr.mark_dirty(b.row_id);
    let ids = aligned_row_ids(&prev, &curr, true);
    assert_eq!(ids, vec![a.row_id, b.row_id]);
    let (p, c) = pack_aligned_gpu_faces(&prev, &curr, &ids);
    assert_eq!(p.len(), c.len());
    assert!(p.iter().zip(c.iter()).all(|(x, y)| x.row_id == y.row_id));
}

#[test]
fn interpolate_wgsl_is_compute_entry() {
    assert!(INTERPOLATE_WGSL.contains("@compute"));
    assert!(INTERPOLATE_WGSL.contains("fn interpolate"));
    assert!(INTERPOLATE_WGSL.contains("dot(pr, c.rot)"));
    assert!(
        INTERPOLATE_WGSL.contains("c.teleport != 0.0"),
        "x00eb snap gate must stay in WGSL twin"
    );
    assert_eq!(std::mem::size_of::<GpuEpochRow>() % 16, 0);
}

#[test]
fn pack_index_override_sentinel_is_max() {
    assert_eq!(PACK_INDEX_MODEL_OVERRIDE, u32::MAX);
}

#[test]
fn fill_entity_pack_index_maps_owner_scope() {
    let mut sheet = EpochSheet::with_capacity(2);
    let a = sheet.alloc_row();
    let b = sheet.alloc_row();
    sheet.owner_scope[a.row_id as usize] = 10;
    sheet.owner_scope[b.row_id as usize] = 20;
    let ids = vec![a.row_id, b.row_id];
    let (_p, c) = pack_aligned_gpu_faces(&sheet, &sheet, &ids);
    let mut map = HashMap::new();
    fill_entity_pack_index(&mut map, &sheet, &c);
    assert_eq!(map.get(&10), Some(&0));
    assert_eq!(map.get(&20), Some(&1));
}

#[test]
fn fill_entity_pack_index_ignores_non_live_skipped_by_pack() {
    let mut sheet = EpochSheet::with_capacity(2);
    let a = sheet.alloc_row();
    let b = sheet.alloc_row();
    sheet.owner_scope[a.row_id as usize] = 10;
    sheet.owner_scope[b.row_id as usize] = 20;
    sheet.tombstone(b).unwrap();
    // Caller mistakenly passes tombstoned id; pack skips it — map must not shift.
    let ids = vec![a.row_id, b.row_id];
    let (_p, c) = pack_aligned_gpu_faces(&sheet, &sheet, &ids);
    assert_eq!(c.len(), 1);
    let mut map = HashMap::new();
    fill_entity_pack_index(&mut map, &sheet, &c);
    assert_eq!(map.get(&10), Some(&0));
    assert!(!map.contains_key(&20));
}

#[test]
fn lerp_gpu_rows_matches_midpoint_translation() {
    let prev = GpuEpochRow {
        pos: [0.0, 0.0, 0.0],
        rot: [0.0, 0.0, 0.0, 1.0],
        scale: [1.0, 1.0, 1.0],
        row_id: 1,
        ..Default::default()
    };
    let curr = GpuEpochRow {
        pos: [2.0, 4.0, 6.0],
        rot: [0.0, 0.0, 0.0, 1.0],
        scale: [1.0, 1.0, 1.0],
        row_id: 1,
        ..Default::default()
    };
    let mid = lerp_gpu_rows(&prev, &curr, 0.5);
    assert!((mid.pos[0] - 1.0).abs() < 1e-5);
    assert!((mid.pos[1] - 2.0).abs() < 1e-5);
    assert!((mid.pos[2] - 3.0).abs() < 1e-5);
}

#[test]
fn lerp_gpu_rows_teleport_snaps_to_curr_at_mid_alpha() {
    // Ghosting regression (x00eb): Spawn/Reparent jump must not mix Prev→Curr.
    let prev = GpuEpochRow {
        pos: [0.0, 0.0, 0.0],
        rot: [0.0, 0.0, 0.0, 1.0],
        scale: [1.0, 1.0, 1.0],
        row_id: 1,
        ..Default::default()
    };
    let curr = GpuEpochRow {
        pos: [10.0, 20.0, 30.0],
        teleport: 1.0,
        rot: [0.0, 0.0, 0.0, 1.0],
        scale: [2.0, 2.0, 2.0],
        row_id: 1,
    };
    let out = lerp_gpu_rows(&prev, &curr, 0.5);
    assert_eq!(out.pos, [10.0, 20.0, 30.0]);
    assert_eq!(out.scale, [2.0, 2.0, 2.0]);
    assert_eq!(out.teleport, 0.0);
}

#[test]
fn display_frame_teleport_pose_ignores_alpha() {
    let mut prev = EpochSheet::with_capacity(1);
    let mut curr = EpochSheet::with_capacity(1);
    let hp = prev.alloc_row();
    let hc = curr.alloc_row();
    assert_eq!(hp.row_id, hc.row_id);
    prev.owner_scope[hp.row_id as usize] = 7;
    curr.owner_scope[hc.row_id as usize] = 7;
    prev.set_transform(hp.row_id, WorldTransformf64::identity_at([0.0, 0.0, 0.0]))
        .unwrap();
    let mut xf = WorldTransformf64::identity_at([5.0, 0.0, 0.0]);
    xf.set_teleport(true);
    curr.set_transform(hc.row_id, xf).unwrap();
    let faces = Arc::new(EpochFaces {
        prev: Arc::new(prev),
        curr: Arc::new(curr),
        published_at_ns: 0,
    });
    let frame = build_display_frame_with_alpha(faces, 0.25);
    let pose = frame.pose_for_entity(7).expect("entity 7");
    assert!(
        (pose.pos[0] - 5.0).abs() < 1e-5,
        "teleport must snap to Curr even at α=0.25; got {:?}",
        pose.pos
    );
}

#[test]
fn lerp_gpu_rows_hemisphere_flip_takes_short_arc() {
    // 180° apart on w axis with opposite signs → without flip, mix goes through zero.
    let prev = GpuEpochRow {
        rot: [0.0, 0.0, 0.0, 1.0],
        scale: [1.0, 1.0, 1.0],
        row_id: 1,
        ..Default::default()
    };
    let curr = GpuEpochRow {
        rot: [0.0, 0.0, 0.0, -1.0],
        scale: [1.0, 1.0, 1.0],
        row_id: 1,
        ..Default::default()
    };
    let mid = lerp_gpu_rows(&prev, &curr, 0.5);
    let len = (mid.rot[0] * mid.rot[0]
        + mid.rot[1] * mid.rot[1]
        + mid.rot[2] * mid.rot[2]
        + mid.rot[3] * mid.rot[3])
        .sqrt();
    assert!((len - 1.0).abs() < 1e-4, "len={len}");
    // After flip, curr ≈ +identity → mid stays near identity (not zero quat).
    assert!(mid.rot[3].abs() > 0.9, "rot={:?}", mid.rot);
}

#[test]
fn build_display_frame_uses_faces_published_at_for_alpha() {
    let mut curr = EpochSheet::with_capacity(1);
    let h = curr.alloc_row();
    curr.owner_scope[h.row_id as usize] = 42;
    curr.set_transform(h.row_id, WorldTransformf64::identity_at([1.0, 0.0, 0.0]))
        .unwrap();
    let prev = curr.clone();
    let start = Instant::now();
    let faces = Arc::new(EpochFaces {
        prev: Arc::new(prev),
        curr: Arc::new(curr),
        published_at_ns: 1, // published_instant(1) ≈ process_start + 1ns
    });
    let frame = build_display_frame(faces, start);
    assert!(frame.pose_for_entity(42).is_some());
    assert_eq!(frame.prev_rows.len(), frame.curr_rows.len());
    // α from faces.published_at_ns, not a second load_pair.
    assert!((0.0..=1.0).contains(&frame.alpha));
}

#[test]
fn pack_aba_reuse_copies_curr_into_prev_face() {
    // Prev: live ghost at row 0. Curr: tombstone then freelist-reuse same row_id.
    let mut prev = EpochSheet::with_capacity(1);
    let old = prev.alloc_row();
    prev.set_transform(old.row_id, WorldTransformf64::identity_at([9.0, 0.0, 0.0]))
        .unwrap();
    let mut curr = prev.clone();
    curr.tombstone(old).unwrap();
    let neu = curr.alloc_row();
    assert_eq!(neu.row_id, old.row_id, "freelist must reuse row_id");
    assert_ne!(neu.generation, old.generation);
    curr.set_transform(neu.row_id, WorldTransformf64::identity_at([1.0, 0.0, 0.0]))
        .unwrap();
    let ids = aligned_row_ids(&prev, &curr, false);
    let (p, c) = pack_aligned_gpu_faces(&prev, &curr, &ids);
    assert_eq!(p.len(), 1);
    assert_eq!(c[0].pos[0], 1.0);
    // Must not lerp from ghost 9.0 → 1.0.
    assert_eq!(p[0].pos[0], 1.0);
}

#[test]
fn s17_begin_display_frame_300_steady_frames_zero_reallocs() {
    let state = EpochViewState::new();
    {
        let mut sheet = EpochSheet::with_capacity(64);
        for i in 0..64u32 {
            let h = sheet.alloc_row();
            sheet.owner_scope[h.row_id as usize] = 100 + i;
            sheet
                .set_transform(
                    h.row_id,
                    WorldTransformf64::identity_at([i as f64, 0.0, 0.0]),
                )
                .unwrap();
        }
        state
            .snapshots
            .publish_arcs(Arc::new(sheet.clone()), Arc::new(sheet), 1);
    }

    let now = Instant::now();
    // Warm up both double-buffered DisplayFrame slots (frames 0 and 1).
    state.begin_display_frame(now);
    state.begin_display_frame(now);

    let before = state.display_frame_realloc_count();
    for _ in 0..300 {
        state.begin_display_frame(now);
        let snap = state
            .display_frame_snapshot()
            .expect("display frame present");
        assert_eq!(snap.curr_rows.len(), 64);
        assert!(snap.pose_for_entity(100).is_some());
        assert!(snap.pose_for_entity(163).is_some());
        drop(snap);
    }
    let after = state.display_frame_realloc_count();
    assert_eq!(
        after - before,
        0,
        "S17 DoD: 300 steady-state begin_display_frame calls must incur 0 reallocations"
    );
}
