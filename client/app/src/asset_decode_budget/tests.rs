use super::room_budget::LOD_FULL_TO_PROXY_DIST_M;
use super::*;

#[test]
fn input_over_budget_errs() {
    let b = AssetDecodeBudget::for_test(8, 1024, 100, 100, 100);
    assert!(b.check_input_bytes(9).is_err());
    assert!(b.check_input_bytes(8).is_ok());
}

#[test]
fn vertex_counter_errs_past_cap() {
    let mut b = AssetDecodeBudget::for_test(1024, 1024, 3, 100, 100);
    assert!(b.add_vertices(2).is_ok());
    assert!(b.add_vertices(2).is_err());
}

#[test]
fn expanded_and_index_and_pixels_counters() {
    let mut b = AssetDecodeBudget::for_test(1024, 10, 100, 5, 4);
    assert!(b.add_expanded_bytes(6).is_ok());
    assert!(b.add_expanded_bytes(5).is_err());

    let mut b = AssetDecodeBudget::for_test(1024, 1024, 100, 5, 4);
    assert!(b.add_indices(5).is_ok());
    assert!(b.add_indices(1).is_err());

    let mut b = AssetDecodeBudget::for_test(1024, 1024, 100, 100, 4);
    assert!(b.add_image_pixels(2, 2).is_ok());
    assert!(b.add_image_pixels(1, 1).is_err());
}

#[test]
fn avatar_budget_caps_fail_closed() {
    let b = AssetDecodeBudget::standard();
    assert!(b.check_avatar_joints(MAX_AVATAR_JOINTS).is_ok());
    assert!(b.check_avatar_joints(MAX_AVATAR_JOINTS + 1).is_err());

    assert!(b
        .check_avatar_morph_targets(MAX_AVATAR_MORPH_TARGETS)
        .is_ok());
    assert!(b
        .check_avatar_morph_targets(MAX_AVATAR_MORPH_TARGETS + 1)
        .is_err());

    assert!(b
        .check_avatar_skeleton_depth(MAX_AVATAR_SKELETON_DEPTH)
        .is_ok());
    assert!(b
        .check_avatar_skeleton_depth(MAX_AVATAR_SKELETON_DEPTH + 1)
        .is_err());
}

#[test]
fn s16_room_asset_budget_caps_entity_and_room_and_evicts_on_retain() {
    let mut tracker = RoomAssetBudgetTracker::with_caps(1_000, 2_000, 100_000, 180_000);

    // Over single-entity vertex cap -> fallback box
    let over_verts = estimate_mesh_usage(1_001, 3_000, None);
    assert!(matches!(
        tracker.try_admit("aaa", over_verts),
        RoomAssetBudgetDecision::FallbackBox { .. }
    ));
    assert_eq!(tracker.total_vertices(), 0);

    // Over single-entity VRAM cap (256x256 RGBA = 262,144 B > 100,000 B) -> fallback box
    let over_vram = estimate_mesh_usage(100, 300, Some((256, 256)));
    assert!(matches!(
        tracker.try_admit("bbb", over_vram),
        RoomAssetBudgetDecision::FallbackBox { .. }
    ));

    // Admit two valid meshes (800 verts each, ~45 KB each)
    let ok_mesh = estimate_mesh_usage(800, 1_500, None);
    assert_eq!(
        tracker.try_admit("m1", ok_mesh),
        RoomAssetBudgetDecision::Accept
    );
    assert_eq!(
        tracker.try_admit("m2", ok_mesh),
        RoomAssetBudgetDecision::Accept
    );
    assert_eq!(tracker.total_vertices(), 1_600);

    // Third mesh exceeds room vertex cap (1,600 + 800 = 2,400 > 2,000) -> fallback box, m1/m2 kept
    assert!(matches!(
        tracker.try_admit("m3", ok_mesh),
        RoomAssetBudgetDecision::FallbackBox { .. }
    ));
    assert_eq!(tracker.total_vertices(), 1_600);

    // Retain only m1 -> frees m2 -> m3 can now be admitted
    let keep: std::collections::HashSet<String> = ["m1".to_string()].into_iter().collect();
    tracker.retain(&keep);
    assert_eq!(tracker.total_vertices(), 800);
    assert_eq!(
        tracker.try_admit("m3", ok_mesh),
        RoomAssetBudgetDecision::Accept
    );
    assert_eq!(tracker.total_vertices(), 1_600);
}

#[test]
fn s16_mesh_lod_hysteresis_and_non_finite_safety() {
    assert_eq!(
        select_mesh_lod(10.0, MeshLodLevel::Full),
        MeshLodLevel::Full
    );
    assert_eq!(
        select_mesh_lod(LOD_FULL_TO_PROXY_DIST_M, MeshLodLevel::Full),
        MeshLodLevel::ProxyBox
    );
    // Inside hysteresis band (42m): ProxyBox stays ProxyBox
    assert_eq!(
        select_mesh_lod(42.0, MeshLodLevel::ProxyBox),
        MeshLodLevel::ProxyBox
    );
    // Drops below LOD_PROXY_TO_FULL_DIST_M (39m): returns to Full
    assert_eq!(
        select_mesh_lod(39.0, MeshLodLevel::ProxyBox),
        MeshLodLevel::Full
    );
    // Non-finite / negative distance fails safe to ProxyBox
    assert_eq!(
        select_mesh_lod(f32::NAN, MeshLodLevel::Full),
        MeshLodLevel::ProxyBox
    );
    assert_eq!(
        select_mesh_lod(-5.0, MeshLodLevel::Full),
        MeshLodLevel::ProxyBox
    );
}

#[test]
fn from_env_with_overrides_clamps_and_ignores_invalid() {
    let budget = AssetDecodeBudget::from_env_with(|key| match key {
        "ALCHEMY_ASSET_MAX_INPUT_BYTES" => Some("67108864".into()),
        "ALCHEMY_ASSET_MAX_VERTICES" => Some("999999999".into()), // exceeds hard ceiling
        "ALCHEMY_ASSET_MAX_INDICES" => Some("0".into()),          // invalid -> default
        "ALCHEMY_ASSET_MAX_IMAGE_PIXELS" => Some("not_a_num".into()), // invalid -> default
        "ALCHEMY_AVATAR_MAX_JOINTS" => Some("128".into()),        // lower than GPU cap -> applied
        "ALCHEMY_AVATAR_MAX_MORPH_TARGETS" => Some("256".into()), // above GPU cap -> clamped
        "ALCHEMY_AVATAR_MAX_SKELETON_DEPTH" => Some("32".into()),
        _ => None,
    });
    assert_eq!(budget.max_input_bytes, 67_108_864);
    assert_eq!(budget.max_expanded_bytes, MAX_EXPANDED_BYTES);
    assert_eq!(budget.max_vertices, HARD_MAX_VERTICES);
    assert_eq!(budget.max_indices, MAX_INDICES);
    assert_eq!(budget.max_image_pixels, MAX_IMAGE_PIXELS);
    assert_eq!(budget.max_avatar_joints, 128);
    assert_eq!(budget.max_avatar_morph_targets, MAX_AVATAR_MORPH_TARGETS);
    assert_eq!(budget.max_avatar_skeleton_depth, 32);
}
