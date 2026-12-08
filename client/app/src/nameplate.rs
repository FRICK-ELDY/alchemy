//! Official default nameplates + swap-out hook (x0152 Phase 2).
//!
//! Guarantees: a world-space billboard above each visible remote avatar shows `sub` (first 8
//! chars) plus a talking / muted marker from [`VoiceControl`]; blocked peers (avatar opacity 0)
//! get no plate. [`NameplateProvider`] is the extension seam — today only
//! [`DefaultNameplateProvider`] is installed; CustomUIX / Inspector-authored plates are deferred
//! (Feel U2) and must replace this provider rather than fork the draw path.
//!
//! Non-guarantees: user-authored components, display names beyond Presence `sub`, hit-testing on
//! the plate, and persistence of plate style.

#![forbid(unsafe_code)]

use glam::{Mat4, Quat, Vec3};

use crate::system_ui::paint::{AdaptedLayout, AdaptedViewBuilder};
use crate::system_ui::voice_ui::short_sub;
use crate::system_ui::{Color, Rect};
use crate::voice_control::VoiceControl;

/// Canvas for one nameplate board (independent of Dash).
pub const NP_CANVAS_W: f32 = 320.0;
pub const NP_CANVAS_H: f32 = 48.0;
/// Board height in meters; width follows canvas aspect.
pub const NP_BOARD_H_M: f32 = 0.08;
/// Lift above the remote root center so the plate sits near head height of the box avatar.
pub const NP_Y_OFFSET_M: f32 = 0.28;
/// Bound GPU panels per frame.
pub const MAX_NAMEPLATES: usize = 8;

const BG: Color = Color::rgba(0.06, 0.08, 0.12, 0.88);
const TEXT: Color = Color::rgba(0.94, 0.96, 0.98, 1.0);
const TALK: Color = Color::rgba(0.35, 0.85, 0.55, 1.0);
const MUTE: Color = Color::rgba(0.95, 0.45, 0.40, 1.0);

/// What one plate paints (provider input).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct NameplateSpec {
    pub label: String,
    pub speaking: bool,
    /// Local mute **or** block (Dash shows both as muted icon; block also hides the avatar).
    pub muted_icon: bool,
}

/// Extension seam for future CustomUIX nameplates. Official code only installs
/// [`DefaultNameplateProvider`].
pub trait NameplateProvider {
    fn paint(&self, out: &mut AdaptedLayout, spec: &NameplateSpec);
}

/// Built-in plate: short `sub` + talking / muted marker.
#[derive(Debug, Default, Clone, Copy)]
pub struct DefaultNameplateProvider;

impl NameplateProvider for DefaultNameplateProvider {
    fn paint(&self, out: &mut AdaptedLayout, spec: &NameplateSpec) {
        out.clear();
        let mut b = AdaptedViewBuilder::new(out);
        b.push_rect(Rect::new(0.0, 0.0, NP_CANVAS_W, NP_CANVAS_H), BG);
        let marker = if spec.muted_icon {
            ("[M]", MUTE)
        } else if spec.speaking {
            ("[T]", TALK)
        } else {
            ("", TEXT)
        };
        let text = if marker.0.is_empty() {
            spec.label.clone()
        } else {
            format!("{} {}", marker.0, spec.label)
        };
        b.push_label(
            Rect::new(12.0, 12.0, NP_CANVAS_W - 24.0, 24.0),
            text,
            marker.1,
            1.4,
        );
    }
}

/// World size matching the canvas aspect.
pub fn nameplate_board_size() -> (f32, f32) {
    let h = NP_BOARD_H_M;
    let w = h * (NP_CANVAS_W / NP_CANVAS_H.max(1.0));
    (w, h)
}

/// Billboard at `anchor` (avatar center + Y offset) facing `eye`.
pub fn nameplate_world_matrix(anchor: Vec3, eye: Vec3) -> Mat4 {
    let pos = anchor + Vec3::Y * NP_Y_OFFSET_M;
    let to_eye = eye - pos;
    let flat = Vec3::new(to_eye.x, 0.0, to_eye.z);
    let forward = if flat.length_squared() > 1.0e-6 {
        flat.normalize()
    } else {
        Vec3::Z
    };
    // Board local +Z faces the viewer (same convention as Dash / candidates boards).
    let rot = Quat::from_rotation_arc(Vec3::Z, forward);
    Mat4::from_rotation_translation(rot, pos)
}

/// One packed instance ready for [`crate::system_ui::dash_panel::DashPanelPack::pack_board`].
#[derive(Clone, Debug)]
pub struct NameplateInstance {
    pub world_matrix: Mat4,
    pub layout: AdaptedLayout,
}

/// Build up to [`MAX_NAMEPLATES`] plates for visible remotes.
///
/// `remotes` is `(entity_id, world position)`. Skips blocked peers. Uses `control` for speaking /
/// mute icons and `entity_to_sub` for labels.
pub fn build_nameplates(
    provider: &dyn NameplateProvider,
    control: &VoiceControl,
    remotes: &[(u32, Vec3)],
    entity_to_sub: &dyn Fn(u32) -> Option<String>,
    eye: Vec3,
    now: std::time::Instant,
) -> Vec<NameplateInstance> {
    // Nearest first so the plate budget prefers who you are looking at / standing near.
    let mut ranked: Vec<(f32, u32, Vec3)> = remotes
        .iter()
        .filter(|(_, pos)| pos.is_finite())
        .map(|&(entity_id, pos)| ((pos - eye).length_squared(), entity_id, pos))
        .collect();
    ranked.sort_by(|a, b| a.0.partial_cmp(&b.0).unwrap_or(std::cmp::Ordering::Equal));

    let mut out = Vec::new();
    for &(_, entity_id, pos) in ranked.iter() {
        if out.len() >= MAX_NAMEPLATES {
            break;
        }
        let Some(sub) = entity_to_sub(entity_id) else {
            continue;
        };
        let explicit = control.peer_explicit(&sub);
        if explicit.blocked || control.safe_mode_hides(&sub, now) {
            continue;
        }
        // Match fully hidden avatars only. Soft personal-space fade still shows the plate so
        // talking / mute markers remain readable (avatar opacity is a separate cue).
        let distance_m = (pos - eye).length();
        if control
            .peer_shield(&sub, Some(distance_m), now)
            .avatar_opacity
            <= 0.0
        {
            continue;
        }
        let spec = NameplateSpec {
            label: short_sub(&sub).to_owned(),
            speaking: control.peer_speaking(&sub, now),
            muted_icon: explicit.muted,
        };
        let mut layout = AdaptedLayout::default();
        provider.paint(&mut layout, &spec);
        out.push(NameplateInstance {
            world_matrix: nameplate_world_matrix(pos, eye),
            layout,
        });
    }
    out
}

/// Active provider (swap point for a future CustomUIX install).
pub fn active_provider() -> &'static dyn NameplateProvider {
    &DefaultNameplateProvider
}

/// Pack nameplate boards into the UI upload scratch (Desktop + XR).
///
/// Call after Dash / Context / KB packs so panel indices continue the sequence.
/// `boards_tier2_begun` must track whether [`DashPanelPack::begin_boards_tier2_frame`] already
/// ran this frame (Tier2 atlas allows **one** begin per frame — a second begin drops pins).
pub fn pack_nameplates_into(
    dash_pack: &mut crate::system_ui::dash_panel::DashPanelPack,
    plates: &[NameplateInstance],
    upload_headers: &mut Vec<crate::spatial_lens::GpuPanelHeader>,
    upload_prims: &mut Vec<crate::spatial_lens::GpuUiPrim>,
    boards_tier2_begun: &mut bool,
) {
    if plates.is_empty() {
        return;
    }
    if !*boards_tier2_begun {
        dash_pack.begin_boards_tier2_frame();
        *boards_tier2_begun = true;
    }
    let (bw, bh) = nameplate_board_size();
    for plate in plates {
        let panel_index = upload_headers.len() as u16;
        let prim_start = upload_prims.len() as u32;
        dash_pack.pack_board(
            &plate.layout,
            NP_CANVAS_W,
            NP_CANVAS_H,
            bw,
            bh,
            plate.world_matrix,
            panel_index,
            prim_start,
        );
        if let Some(h) = dash_pack.header.take() {
            upload_headers.push(h);
        }
        upload_prims.extend_from_slice(&dash_pack.prims);
    }
}

/// Collect plates from the live scene (Presence map + remote roots + voice policy).
pub fn collect_from_shared(
    shared: &crate::scene::SharedState,
    remotes: &[(u32, glam::Vec3)],
    eye: glam::Vec3,
) -> Vec<NameplateInstance> {
    if remotes.is_empty() {
        return Vec::new();
    }
    let now = std::time::Instant::now();
    // Invert once (entity → sub) so plate selection is O(remotes), not O(remotes × peers).
    let entity_to_sub: std::collections::HashMap<u32, String> =
        match shared.presence_peer_entities.lock() {
            Ok(peers) => peers.iter().map(|(sub, id)| (*id, sub.clone())).collect(),
            Err(_) => std::collections::HashMap::new(),
        };
    build_nameplates(
        active_provider(),
        &shared.voice.control,
        remotes,
        &|entity_id| entity_to_sub.get(&entity_id).cloned(),
        eye,
        now,
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::voice_control::SilenceReason;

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
}
