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
use crate::voice::control::VoiceControl;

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

/// One packed instance ready for test assertions.
#[cfg(test)]
#[allow(dead_code)]
#[derive(Clone, Debug)]
pub struct NameplateInstance {
    pub world_matrix: Mat4,
    pub layout: AdaptedLayout,
}

/// Build up to [`MAX_NAMEPLATES`] plates for visible remotes.
///
/// `remotes` is `(entity_id, world position)`. Skips blocked peers. Uses `control` for speaking /
/// mute icons and `entity_to_sub` for labels.
#[cfg(test)]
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

struct CachedNameplate {
    spec: NameplateSpec,
    prims: Vec<crate::spatial_lens::GpuUiPrim>,
    panel_index: u16,
    uses_tier2: bool,
}

/// Per-surface retained cache for world-space nameplates (#574).
///
/// Reuses the `entity_id -> sub` inverse map and distance-ranking scratch across frames,
/// and caches packed [`GpuUiPrim`]s per visible remote entity so unchanged plates only
/// update their billboard world matrix (zero `AdaptedLayout` / glyph repack on clean frames).
#[derive(Default)]
pub struct NameplateCache {
    entity_to_sub: std::collections::HashMap<u32, String>,
    seen_peer_ids: Vec<u32>,
    ranked: Vec<(f32, u32, Vec3)>,
    entries: std::collections::HashMap<u32, CachedNameplate>,
    layout_scratch: AdaptedLayout,
    spans_scratch: Vec<crate::system_ui::paint::GpuPrimSpan>,
    active_ids: Vec<u32>,
}

impl NameplateCache {
    /// Pack visible remote nameplates into `upload_headers` / `upload_prims`, reusing cached
    /// GPU prims whenever a peer's [`NameplateSpec`] is unchanged.
    ///
    /// Returns `true` when at least one nameplate panel was emitted.
    #[allow(clippy::too_many_arguments)]
    pub fn pack_from_shared(
        &mut self,
        shared: &crate::scene::SharedState,
        dash_pack: &mut crate::system_ui::dash_panel::DashPanelPack,
        remotes: &[(u32, Vec3)],
        eye: Vec3,
        upload_headers: &mut Vec<crate::spatial_lens::GpuPanelHeader>,
        upload_prims: &mut Vec<crate::spatial_lens::GpuUiPrim>,
        boards_tier2_begun: &mut bool,
    ) -> bool {
        if remotes.is_empty() {
            self.entries.clear();
            self.entity_to_sub.clear();
            return false;
        }
        // Sync entity_id -> sub in place so steady frames avoid per-peer String allocations (#574).
        self.seen_peer_ids.clear();
        if let Ok(peers) = shared.presence_peer_entities.lock() {
            for (sub, &id) in peers.iter() {
                self.seen_peer_ids.push(id);
                match self.entity_to_sub.entry(id) {
                    std::collections::hash_map::Entry::Occupied(mut e) => {
                        if e.get().as_str() != sub.as_str() {
                            e.get_mut().clear();
                            e.get_mut().push_str(sub);
                        }
                    }
                    std::collections::hash_map::Entry::Vacant(e) => {
                        e.insert(sub.clone());
                    }
                }
            }
        }
        self.entity_to_sub
            .retain(|id, _| self.seen_peer_ids.contains(id));
        let now = std::time::Instant::now();
        self.pack_with_provider(
            active_provider(),
            &shared.voice.control,
            dash_pack,
            remotes,
            eye,
            now,
            upload_headers,
            upload_prims,
            boards_tier2_begun,
        )
    }

    #[allow(clippy::too_many_arguments)]
    fn pack_with_provider(
        &mut self,
        provider: &dyn NameplateProvider,
        control: &VoiceControl,
        dash_pack: &mut crate::system_ui::dash_panel::DashPanelPack,
        remotes: &[(u32, Vec3)],
        eye: Vec3,
        now: std::time::Instant,
        upload_headers: &mut Vec<crate::spatial_lens::GpuPanelHeader>,
        upload_prims: &mut Vec<crate::spatial_lens::GpuUiPrim>,
        boards_tier2_begun: &mut bool,
    ) -> bool {
        self.ranked.clear();
        for &(entity_id, pos) in remotes {
            if pos.is_finite() {
                self.ranked
                    .push(((pos - eye).length_squared(), entity_id, pos));
            }
        }
        self.ranked
            .sort_by(|a, b| a.0.partial_cmp(&b.0).unwrap_or(std::cmp::Ordering::Equal));

        // If `tier2_boards` opens a new pin epoch this frame (either already started by
        // KB/Context boards or triggered by any cache-missing nameplate below), cached plates
        // referencing Tier2 glyphs must repack so their glyphs stay pinned (#574).
        let mut need_tier2_repin = *boards_tier2_begun;
        if !need_tier2_repin {
            let mut probe_emitted = 0usize;
            for &(_, entity_id, pos) in &self.ranked {
                if probe_emitted >= MAX_NAMEPLATES {
                    break;
                }
                let Some(sub) = self.entity_to_sub.get(&entity_id) else {
                    continue;
                };
                let explicit = control.peer_explicit(sub);
                if explicit.blocked || control.safe_mode_hides(sub, now) {
                    continue;
                }
                let distance_m = (pos - eye).length();
                if control
                    .peer_shield(sub, Some(distance_m), now)
                    .avatar_opacity
                    <= 0.0
                {
                    continue;
                }
                let short = short_sub(sub);
                let speaking = control.peer_speaking(sub, now);
                let hit = self.entries.get(&entity_id).is_some_and(|e| {
                    e.spec.label == short
                        && e.spec.speaking == speaking
                        && e.spec.muted_icon == explicit.muted
                });
                if !hit {
                    need_tier2_repin = true;
                    break;
                }
                probe_emitted += 1;
            }
        }

        self.active_ids.clear();
        let (bw, bh) = nameplate_board_size();
        let mut emitted = 0usize;

        for i in 0..self.ranked.len() {
            if emitted >= MAX_NAMEPLATES {
                break;
            }
            let (_, entity_id, pos) = self.ranked[i];
            let Some(sub) = self.entity_to_sub.get(&entity_id) else {
                continue;
            };
            let explicit = control.peer_explicit(sub);
            if explicit.blocked || control.safe_mode_hides(sub, now) {
                continue;
            }
            let distance_m = (pos - eye).length();
            if control
                .peer_shield(sub, Some(distance_m), now)
                .avatar_opacity
                <= 0.0
            {
                continue;
            }
            let short = short_sub(sub);
            let speaking = control.peer_speaking(sub, now);
            let muted_icon = explicit.muted;
            let panel_index = upload_headers.len() as u16;
            let prim_start = upload_prims.len() as u32;

            let cache_hit = self.entries.get(&entity_id).is_some_and(|e| {
                (!need_tier2_repin || !e.uses_tier2)
                    && e.spec.label == short
                    && e.spec.speaking == speaking
                    && e.spec.muted_icon == muted_icon
            });
            if !cache_hit {
                let spec = NameplateSpec {
                    label: short.to_owned(),
                    speaking,
                    muted_icon,
                };
                if !*boards_tier2_begun {
                    dash_pack.begin_boards_tier2_frame();
                    *boards_tier2_begun = true;
                }
                provider.paint(&mut self.layout_scratch, &spec);
                let entry = self
                    .entries
                    .entry(entity_id)
                    .or_insert_with(|| CachedNameplate {
                        spec: spec.clone(),
                        prims: Vec::new(),
                        panel_index,
                        uses_tier2: false,
                    });
                entry.spec = spec;
                entry.panel_index = panel_index;
                crate::system_ui::paint::pack_paint_to_gpu(
                    &self.layout_scratch,
                    NP_CANVAS_W,
                    NP_CANVAS_H,
                    panel_index,
                    &mut entry.prims,
                    &mut self.spans_scratch,
                    Some((
                        &mut dash_pack.tier2_boards,
                        crate::spatial_lens::Tier2GpuSlot::Boards,
                    )),
                );
                entry.uses_tier2 = entry.prims.iter().any(|p| {
                    ((p.panel_and_kind >> 24) as u8 & alchemy_ui_text::FLAG_TIER2_RASTER) != 0
                });
            } else if let Some(entry) = self.entries.get_mut(&entity_id) {
                if entry.panel_index != panel_index {
                    for p in &mut entry.prims {
                        let kind_flags = p.panel_and_kind & !0xffff;
                        p.panel_and_kind = kind_flags | u32::from(panel_index);
                    }
                    entry.panel_index = panel_index;
                }
            }

            if let Some(entry) = self.entries.get(&entity_id) {
                upload_headers.push(crate::spatial_lens::GpuPanelHeader {
                    world_matrix: nameplate_world_matrix(pos, eye).to_cols_array_2d(),
                    dimensions: [NP_CANVAS_W, NP_CANVAS_H, bw, bh],
                    prim_start_index: prim_start,
                    prim_count: entry.prims.len() as u32,
                    lod_level: 0,
                    _pad: 0,
                });
                upload_prims.extend_from_slice(&entry.prims);
                self.active_ids.push(entity_id);
                emitted += 1;
            }
        }

        self.entries.retain(|id, _| self.active_ids.contains(id));
        emitted > 0
    }
}

#[cfg(test)]
mod tests {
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
}
