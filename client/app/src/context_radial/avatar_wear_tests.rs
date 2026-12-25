//! Unit tests for the dedicated summoned-avatar wear Context Radial mode (s-1154).

use glam::Mat4;

use super::{
    build_avatar_wear_items, ContextEvent, ContextItemId, ContextRadialMode, ContextRadialState,
    ContextRadialUix, HandSide,
};

fn sector_center_px(canvas_w: f32, canvas_h: f32, idx: usize, total: usize) -> (f32, f32) {
    let cx = canvas_w * 0.5;
    let cy = canvas_h * 0.5;
    let radius = 126.0;
    let sector = std::f32::consts::TAU / (total as f32);
    let theta = (idx as f32 + 0.5) * sector - std::f32::consts::FRAC_PI_2;
    (cx + radius * theta.cos(), cy + radius * theta.sin())
}

#[test]
fn avatar_wear_mode_builds_two_sectors_and_fires_wear_or_cancel() {
    let mut radial = ContextRadialState {
        canvas_w: 960.0,
        canvas_h: 540.0,
        ..Default::default()
    };
    radial.open_avatar_wear_desktop(500);
    assert_eq!(
        radial.mode,
        ContextRadialMode::AvatarWear {
            target_entity_id: 500
        }
    );
    assert_eq!(radial.avatar_wear_target(), Some(500));

    let items = build_avatar_wear_items(true);
    assert_eq!(items.len(), 2);
    assert_eq!(items[0].id, ContextItemId::AvatarWear);
    assert!(items[0].enabled);
    assert!(items[0].label.contains("Wear") && items[0].label.contains("着る"));
    assert_eq!(items[1].id, ContextItemId::AvatarCancel);
    assert!(items[1].enabled);
    assert!(items[1].label.contains("Cancel") && items[1].label.contains("キャンセル"));
    radial.set_items(items);

    // Sync through UIX to verify 2-sector ArcLayout builds cleanly without panics.
    let mut uix = ContextRadialUix::new();
    uix.sync(&radial, Mat4::IDENTITY, false, None);
    assert!(!uix.engine().canvases().is_empty());

    // Release on sector 0 (Wear) fires AvatarWear and closes radial, resetting mode to Standard.
    let (wx, wy) = sector_center_px(radial.canvas_w, radial.canvas_h, 0, 2);
    radial.set_pointer(wx, wy);
    radial.primary_down = true;
    assert_eq!(radial.tick_interaction(), ContextEvent::None);
    assert_eq!(radial.hover, Some(0));
    radial.primary_down = false;
    assert_eq!(
        radial.tick_interaction(),
        ContextEvent::Fired(ContextItemId::AvatarWear)
    );
    assert!(!radial.open);
    assert_eq!(radial.mode, ContextRadialMode::Standard);

    // Re-open on XR hand and release on sector 1 (Cancel) -> fires AvatarCancel and closes.
    radial.open_avatar_wear_xr(HandSide::Left, 501);
    radial.set_items(build_avatar_wear_items(true));
    let (cx, cy) = sector_center_px(radial.canvas_w, radial.canvas_h, 1, 2);
    radial.set_pointer(cx, cy);
    radial.primary_down = true;
    assert_eq!(radial.tick_interaction(), ContextEvent::None);
    radial.primary_down = false;
    assert_eq!(
        radial.tick_interaction(),
        ContextEvent::Fired(ContextItemId::AvatarCancel)
    );
    assert!(!radial.open);
    assert_eq!(radial.mode, ContextRadialMode::Standard);
}

#[test]
fn avatar_wear_disabled_for_non_owner_never_fires_and_shows_denial_status() {
    let mut radial = ContextRadialState {
        canvas_w: 960.0,
        canvas_h: 540.0,
        ..Default::default()
    };
    radial.open_avatar_wear_desktop(500);
    radial.set_items(build_avatar_wear_items(false));

    let (wx, wy) = sector_center_px(radial.canvas_w, radial.canvas_h, 0, 2);
    radial.set_pointer(wx, wy);
    radial.primary_down = true;
    assert_eq!(radial.tick_interaction(), ContextEvent::None);
    assert_eq!(radial.hover, None, "disabled Wear sector must not hover");
    radial.primary_down = false;
    assert_eq!(radial.tick_interaction(), ContextEvent::None);
    assert!(
        radial.open,
        "disabled Wear click keeps menu open with reason"
    );
    assert!(
        radial.status.contains("owner"),
        "expected owner-only denial status, got: {}",
        radial.status
    );

    // Cancel remains enabled and cleanly closes.
    let (cx, cy) = sector_center_px(radial.canvas_w, radial.canvas_h, 1, 2);
    radial.set_pointer(cx, cy);
    radial.primary_down = true;
    let _ = radial.tick_interaction();
    radial.primary_down = false;
    assert_eq!(
        radial.tick_interaction(),
        ContextEvent::Fired(ContextItemId::AvatarCancel)
    );
    assert!(!radial.open);
}
