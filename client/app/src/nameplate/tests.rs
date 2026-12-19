use super::*;
use crate::voice::control::SilenceReason;

#[test]
fn default_provider_paints_label_and_markers() {
    let p = DefaultNameplateProvider;
    let mut layout = AdaptedLayout::default();
    p.paint(
        &mut layout,
        &NameplateSpec {
            label: "abcd1234".into(),
            speaking: true,
            muted_icon: false,
        },
    );
    assert!(
        !layout.paint.prims.is_empty(),
        "speaking plate must emit prims"
    );
    layout.clear();
    p.paint(
        &mut layout,
        &NameplateSpec {
            label: "abcd1234".into(),
            speaking: false,
            muted_icon: true,
        },
    );
    assert!(!layout.paint.prims.is_empty());
}

#[test]
fn build_skips_blocked_and_caps_count() {
    let control = VoiceControl::default();
    control.toggle("blocked-user", SilenceReason::Blocked);
    let remotes: Vec<(u32, Vec3)> = (0..20)
        .map(|i| (i, Vec3::new(i as f32, 0.0, 0.0)))
        .collect();
    let plates = build_nameplates(
        active_provider(),
        &control,
        &remotes,
        &|id| {
            if id == 0 {
                Some("blocked-user".into())
            } else {
                Some(format!("peer-{id:02}-xxxx"))
            }
        },
        Vec3::new(0.0, 1.6, 4.0),
        std::time::Instant::now(),
    );
    assert!(plates.len() <= MAX_NAMEPLATES);
    assert!(
        plates.len() >= MAX_NAMEPLATES.saturating_sub(1),
        "blocked peer skipped but others kept"
    );
}

#[test]
fn billboard_faces_viewer_on_xz() {
    let m = nameplate_world_matrix(Vec3::ZERO, Vec3::new(0.0, 1.0, 5.0));
    let z = m.transform_vector3(Vec3::Z);
    assert!(z.z > 0.5, "plate +Z should face +Z eye, got {z:?}");
}

#[test]
fn nameplate_cache_reuses_packed_prims_until_spec_changes() {
    use std::sync::atomic::{AtomicUsize, Ordering};

    struct CountingProvider(AtomicUsize);
    impl NameplateProvider for CountingProvider {
        fn paint(&self, out: &mut AdaptedLayout, spec: &NameplateSpec) {
            self.0.fetch_add(1, Ordering::Relaxed);
            DefaultNameplateProvider.paint(out, spec);
        }
    }

    let provider = CountingProvider(AtomicUsize::new(0));
    let control = VoiceControl::default();
    let mut cache = NameplateCache::default();
    cache.entity_to_sub.insert(42, "peer-42-abcdef".into());
    let mut dash_pack = crate::system_ui::dash_panel::DashPanelPack::default();
    let remotes = [(42u32, Vec3::new(0.0, 1.5, -2.0))];
    let eye = Vec3::new(0.0, 1.6, 0.0);
    let now = std::time::Instant::now();

    let mut headers = Vec::new();
    let mut prims = Vec::new();
    let mut begun = false;
    assert!(cache.pack_with_provider(
        &provider,
        &control,
        &mut dash_pack,
        &remotes,
        eye,
        now,
        &mut headers,
        &mut prims,
        &mut begun,
    ));
    assert_eq!(provider.0.load(Ordering::Relaxed), 1);
    assert_eq!(headers.len(), 1);
    assert!(!prims.is_empty());

    // Second frame with identical spec (even if camera moved) must hit cache (0 paints).
    headers.clear();
    prims.clear();
    begun = false;
    assert!(cache.pack_with_provider(
        &provider,
        &control,
        &mut dash_pack,
        &remotes,
        Vec3::new(1.0, 1.6, 0.0),
        now,
        &mut headers,
        &mut prims,
        &mut begun,
    ));
    assert_eq!(
        provider.0.load(Ordering::Relaxed),
        1,
        "unchanged spec must not repaint"
    );
    assert!(!begun, "cache hit must not touch boards Tier2 frame");

    // Toggling mute changes NameplateSpec -> exactly one repaint.
    control.toggle("peer-42-abcdef", SilenceReason::Muted);
    headers.clear();
    prims.clear();
    assert!(cache.pack_with_provider(
        &provider,
        &control,
        &mut dash_pack,
        &remotes,
        eye,
        now,
        &mut headers,
        &mut prims,
        &mut begun,
    ));
    assert_eq!(provider.0.load(Ordering::Relaxed), 2);

    // Removing the peer prunes its cached entry.
    headers.clear();
    prims.clear();
    assert!(!cache.pack_with_provider(
        &provider,
        &control,
        &mut dash_pack,
        &[],
        eye,
        now,
        &mut headers,
        &mut prims,
        &mut begun,
    ));
    assert!(cache.entries.is_empty());
}
