//! Pure CPU scene layout, bundled shape list, dawn palette, and camera framing for `gateway_scene` (s-981 / s-982 / s-983 / s-985).
//!
//! Guarantees:
//! - Uses only client-bundled simple shapes (`Cube`, `Octahedron`, `Cone`, `Sphere`) and static
//!   linear RGB colors — no external files, no network, no shared `SceneStore`.
//! - Produces finite camera matrices and clamps focus NDC offsets so narrow/wide viewports keep
//!   the crystal and pedestal framed without NaN/Inf.
//! - Reflects [`GardenVisualState`] (crystal hover/press/focus/drag, pedestal highlight, sequential
//!   bridge scaffolds, and lit far-island beacon — including reduced-motion instant completion)
//!   deterministically via [`fill_garden_objects`] with zero per-frame allocations.
//!
//! Non-guarantees:
//! - Optional progressive scenery staging and particle budgeting (see `scenery/`).

#![forbid(unsafe_code)]

use glam::{Mat4, Quat, Vec3};

use super::state::{GardenTouchPhase, GardenVisualState, BRIDGE_SCAFFOLD_COUNT};

/// Maximum number of simple-shape objects emitted by [`fill_garden_objects`] (pre-allocated in GPU
/// uniform buffer so spawning all bridge scaffolds and lighting the far beacon never reallocates).
pub const MAX_GARDEN_OBJECTS: usize = 24;

/// Linear RGB fallback clear color matching the lower dawn sky.
pub const DAWN_SKY_CLEAR: [f64; 4] = [0.05, 0.04, 0.11, 1.0];

/// Resting world-space position of the floating crystal on the near island (left of the pedestal).
pub const CRYSTAL_IDLE_POS: [f32; 3] = [-0.78, 0.72, 0.35];

/// World-space center of the pedestal sitting at the start of the bridge path.
pub const PEDESTAL_POS: [f32; 3] = [0.0, -0.10, 0.05];

/// World-space position of the crystal once placed atop the pedestal.
pub const CRYSTAL_PLACED_POS: [f32; 3] = [0.0, 0.62, 0.05];

/// Horizontal drag plane elevation while dragging the crystal toward the pedestal.
pub const CRYSTAL_DRAG_Y: f32 = 0.76;

/// Z coordinates of the sequential bridge scaffolds spanning the gap to the far island.
const BRIDGE_SCAFFOLD_Z: [f32; BRIDGE_SCAFFOLD_COUNT as usize] = [-1.05, -1.90, -2.75, -3.60];

/// Bundled primitive geometry kind used by the minimal local garden.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum GardenShape {
    Cube,
    Octahedron,
    Cone,
    Sphere,
}

/// Semantic role of each object in the minimal onboarding garden.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum GardenRole {
    NearIsland,
    FarIsland,
    Pedestal,
    PedestalRing,
    Crystal,
    FirstScaffold,
    BridgeScaffold,
    GuideDot,
    FarBeacon,
    FarBeaconHalo,
    DistantScenery,
}

/// One simple-shape draw item in the minimal onboarding garden.
#[derive(Clone, Copy, Debug)]
pub struct GardenObject {
    #[cfg_attr(not(test), allow(dead_code))]
    pub role: GardenRole,
    pub shape: GardenShape,
    pub position: [f32; 3],
    pub rotation_euler_y: f32,
    pub scale: [f32; 3],
    pub base_color: [f32; 3],
    pub emissive: [f32; 3],
}

impl GardenObject {
    /// Model matrix (`T * R_y * S`) for this garden object.
    #[inline]
    pub fn model_matrix(&self) -> Mat4 {
        let pos = Vec3::from_array(self.position);
        let rot = Quat::from_rotation_y(self.rotation_euler_y);
        let scale = Vec3::from_array(self.scale);
        Mat4::from_scale_rotation_translation(scale, rot, pos)
    }

    /// Rotation-only matrix for transforming vertex normals on non-uniformly scaled objects.
    /// Returns the inverse-transpose of the upper-left 3x3 stored in a `Mat4`.
    #[inline]
    pub fn normal_matrix(&self) -> Mat4 {
        let sx = if self.scale[0].abs() > 1e-5 {
            1.0 / self.scale[0]
        } else {
            1.0
        };
        let sy = if self.scale[1].abs() > 1e-5 {
            1.0 / self.scale[1]
        } else {
            1.0
        };
        let sz = if self.scale[2].abs() > 1e-5 {
            1.0 / self.scale[2]
        } else {
            1.0
        };
        let rot = Quat::from_rotation_y(self.rotation_euler_y);
        Mat4::from_quat(rot) * Mat4::from_scale(Vec3::new(sx, sy, sz))
    }
}

/// Fixed local camera for the onboarding garden (independent of shared-world `user_root`).
#[derive(Clone, Copy, Debug)]
pub struct GardenCamera {
    pub eye: Vec3,
    pub target: Vec3,
    pub up: Vec3,
    pub fov_y_rad: f32,
    pub near: f32,
    pub far: f32,
}

impl Default for GardenCamera {
    fn default() -> Self {
        Self {
            eye: Vec3::new(0.0, 2.35, 5.4),
            target: Vec3::new(0.0, 0.35, -1.2),
            up: Vec3::Y,
            fov_y_rad: 42.0_f32.to_radians(),
            near: 0.1,
            far: 80.0,
        }
    }
}

/// Compute the NDC offset `[ox, oy]` that centers the garden camera's optical axis inside an
/// optional unobstructed viewport rectangle (`[x, y, w, h]` in logical dp, top-left origin).
///
/// Returns `[0.0, 0.0]` when no sub-rect is provided or inputs are degenerate/non-finite.
pub fn garden_focus_ndc_offset(
    canvas_w: f32,
    canvas_h: f32,
    garden_rect: Option<[f32; 4]>,
) -> [f32; 2] {
    let Some([rx, ry, rw, rh]) = garden_rect else {
        return [0.0, 0.0];
    };
    if !canvas_w.is_finite()
        || !canvas_h.is_finite()
        || canvas_w <= 1.0
        || canvas_h <= 1.0
        || !rx.is_finite()
        || !ry.is_finite()
        || !rw.is_finite()
        || !rh.is_finite()
        || rw <= 1.0
        || rh <= 1.0
    {
        return [0.0, 0.0];
    }
    let cx = (rx + rw * 0.5).clamp(0.0, canvas_w);
    let cy = (ry + rh * 0.5).clamp(0.0, canvas_h);
    // Screen top-left (0, 0) maps to NDC (-1, +1); bottom-right (W, H) maps to (+1, -1).
    let ndc_x = ((cx / canvas_w) * 2.0 - 1.0).clamp(-0.48, 0.48);
    let ndc_y = (1.0 - (cy / canvas_h) * 2.0).clamp(-0.48, 0.48);
    [ndc_x, ndc_y]
}

/// Build `(view, proj, view_proj)` for the local garden camera, applying an optional off-center
/// NDC shift so the crystal and pedestal frame inside the unobstructed Welcome garden region.
pub fn garden_view_proj(aspect: f32, focus_ndc_offset: [f32; 2]) -> (Mat4, Mat4, Mat4) {
    let cam = GardenCamera::default();
    let safe_aspect = if aspect.is_finite() && aspect > 0.05 {
        aspect.clamp(0.25, 8.0)
    } else {
        16.0 / 9.0
    };
    let ox = if focus_ndc_offset[0].is_finite() {
        focus_ndc_offset[0].clamp(-0.48, 0.48)
    } else {
        0.0
    };
    let oy = if focus_ndc_offset[1].is_finite() {
        focus_ndc_offset[1].clamp(-0.48, 0.48)
    } else {
        0.0
    };
    let view = Mat4::look_at_rh(cam.eye, cam.target, cam.up);
    let mut proj = Mat4::perspective_rh(cam.fov_y_rad, safe_aspect, cam.near, cam.far);
    // Off-center projection shift: adds (ox * w, oy * w) to clip (x, y) without distorting depth.
    proj.z_axis.x -= ox;
    proj.z_axis.y -= oy;
    let view_proj = proj * view;
    (view, proj, view_proj)
}

/// Build the pedestal [`GardenObject`] (SSoT for both GPU rendering and 3D ray hit-testing).
pub fn pedestal_object() -> GardenObject {
    GardenObject {
        role: GardenRole::Pedestal,
        shape: GardenShape::Cube,
        position: PEDESTAL_POS,
        rotation_euler_y: 0.18,
        scale: [1.05, 0.34, 1.05],
        base_color: [0.22, 0.25, 0.38],
        emissive: [0.02, 0.03, 0.06],
    }
}

/// Build the crystal [`GardenObject`] for the given [`GardenVisualState`] (SSoT for both GPU
/// rendering and 3D ray hit-testing).
pub fn crystal_object_for_state(visual: GardenVisualState) -> GardenObject {
    let highlighted = visual.hovered || visual.keyboard_focused;
    let placed = visual.phase.is_crystal_placed();
    let complete = visual.phase.is_complete();
    let selected = visual.phase == GardenTouchPhase::FirstScaffoldSpawned;

    let position = if visual.dragging {
        visual.drag_world_pos.unwrap_or(CRYSTAL_IDLE_POS)
    } else if placed {
        CRYSTAL_PLACED_POS
    } else {
        let lift = if visual.pressed {
            -0.04
        } else if highlighted {
            0.05
        } else if selected {
            0.03
        } else {
            0.0
        };
        [
            CRYSTAL_IDLE_POS[0],
            CRYSTAL_IDLE_POS[1] + lift,
            CRYSTAL_IDLE_POS[2],
        ]
    };

    let (rot_y, scale_mul) = if visual.dragging {
        (0.72, 1.12)
    } else if complete {
        (0.78, 1.08)
    } else if placed {
        (0.66, 1.05)
    } else if visual.pressed {
        (0.58, 0.96)
    } else if highlighted {
        (0.56, 1.10)
    } else if selected {
        (0.50, 1.04)
    } else {
        (0.42, 1.0)
    };

    let (base_color, emissive) = if complete {
        ([0.72, 0.98, 1.0], [0.54, 0.86, 0.96])
    } else if visual.dragging || visual.pressed {
        ([0.78, 0.92, 1.0], [0.52, 0.68, 0.92])
    } else if placed {
        ([0.62, 0.90, 1.0], [0.40, 0.72, 0.88])
    } else if highlighted {
        ([0.72, 0.80, 1.0], [0.42, 0.50, 0.84])
    } else if selected {
        ([0.58, 0.78, 1.0], [0.30, 0.46, 0.78])
    } else {
        ([0.68, 0.46, 0.98], [0.28, 0.16, 0.52])
    };

    GardenObject {
        role: GardenRole::Crystal,
        shape: GardenShape::Octahedron,
        position,
        rotation_euler_y: rot_y,
        scale: [0.68 * scale_mul, 1.08 * scale_mul, 0.68 * scale_mul],
        base_color,
        emissive,
    }
}

/// Populate `out` in-place (zero heap allocation when capacity >= [`MAX_GARDEN_OBJECTS`]) with
/// the onboarding garden objects for `visual`.
pub fn fill_garden_objects(out: &mut Vec<GardenObject>, visual: GardenVisualState) {
    out.clear();
    let highlighted = visual.hovered || visual.keyboard_focused;
    let visible_scaffolds = visual.phase.visible_scaffolds();
    let complete = visual.phase.is_complete();
    let inviting_drop = visual.pedestal_hovered
        || visual.dragging
        || visual.phase == GardenTouchPhase::FirstScaffoldSpawned;

    let (ring_base, ring_emissive) = if complete {
        ([0.66, 0.98, 0.96], [0.46, 0.82, 0.84])
    } else if visual.pedestal_hovered {
        ([0.60, 0.96, 1.0], [0.42, 0.78, 0.94])
    } else if inviting_drop || highlighted {
        ([0.46, 0.82, 1.0], [0.26, 0.54, 0.82])
    } else {
        ([0.30, 0.56, 0.78], [0.10, 0.22, 0.36])
    };

    // Near island: dark navy-slate floating platform + tapered under-rock.
    out.push(GardenObject {
        role: GardenRole::NearIsland,
        shape: GardenShape::Cube,
        position: [0.0, -0.45, 0.15],
        rotation_euler_y: 0.18,
        scale: [3.2, 0.38, 2.7],
        base_color: [0.14, 0.17, 0.28],
        emissive: [0.01, 0.015, 0.03],
    });
    out.push(GardenObject {
        role: GardenRole::NearIsland,
        shape: GardenShape::Cone,
        position: [0.0, -1.25, 0.15],
        rotation_euler_y: 0.18,
        // Negative Y scale flips the unit cone upside-down for a floating-island spire.
        scale: [2.75, -1.25, 2.35],
        base_color: [0.09, 0.11, 0.20],
        emissive: [0.0, 0.0, 0.0],
    });
    // Pedestal sitting at the near end of the bridge path.
    out.push(pedestal_object());
    // Glowing accent trim atop the pedestal (brightens on hover/focus/drop/completion).
    out.push(GardenObject {
        role: GardenRole::PedestalRing,
        shape: GardenShape::Cube,
        position: [PEDESTAL_POS[0], PEDESTAL_POS[1] + 0.19, PEDESTAL_POS[2]],
        rotation_euler_y: 0.18,
        scale: if visual.pedestal_hovered || complete {
            [0.90, 0.06, 0.90]
        } else {
            [0.82, 0.05, 0.82]
        },
        base_color: ring_base,
        emissive: ring_emissive,
    });
    // Floating or pedestal-seated crystal.
    out.push(crystal_object_for_state(visual));

    // Sequential bridge scaffolds spanning from the near island to the far island (s-982 / s-983).
    for (idx, &z) in BRIDGE_SCAFFOLD_Z
        .iter()
        .take(usize::from(visible_scaffolds))
        .enumerate()
    {
        let role = if idx == 0 {
            GardenRole::FirstScaffold
        } else {
            GardenRole::BridgeScaffold
        };
        let (trim_base, trim_emissive) = if complete {
            ([0.64, 0.96, 1.0], [0.42, 0.78, 0.92])
        } else {
            ([0.46, 0.84, 1.0], [0.24, 0.50, 0.76])
        };
        out.push(GardenObject {
            role,
            shape: GardenShape::Cube,
            position: [0.0, -0.18, z],
            rotation_euler_y: 0.0,
            scale: [1.42, 0.18, 0.78],
            base_color: [0.22, 0.30, 0.46],
            emissive: [0.06, 0.14, 0.24],
        });
        out.push(GardenObject {
            role,
            shape: GardenShape::Cube,
            position: [0.0, -0.07, z],
            rotation_euler_y: 0.0,
            scale: [1.20, 0.04, 0.58],
            base_color: trim_base,
            emissive: trim_emissive,
        });
    }

    // Broken light guide leading from the pedestal toward the far island (brightens as scaffolds appear).
    let guide_specs: [([f32; 3], [f32; 3], u8); 3] = [
        ([0.0, -0.02, -0.95], [0.30, 0.04, 0.42], 1),
        ([0.0, 0.01, -1.70], [0.26, 0.04, 0.36], 2),
        ([0.0, 0.04, -2.40], [0.20, 0.035, 0.28], 3),
    ];
    for (pos, scale, threshold) in guide_specs {
        let lit = visible_scaffolds >= threshold;
        out.push(GardenObject {
            role: GardenRole::GuideDot,
            shape: GardenShape::Cube,
            position: pos,
            rotation_euler_y: 0.0,
            scale,
            base_color: if complete {
                [0.68, 0.98, 1.0]
            } else if lit {
                [0.54, 0.88, 1.0]
            } else {
                [0.40, 0.72, 0.95]
            },
            emissive: if complete {
                [0.44, 0.78, 0.94]
            } else if lit {
                [0.28, 0.52, 0.78]
            } else {
                [0.14, 0.24, 0.42]
            },
        });
    }

    // Far island across the gap.
    out.push(GardenObject {
        role: GardenRole::FarIsland,
        shape: GardenShape::Cube,
        position: [0.0, -0.25, -5.2],
        rotation_euler_y: -0.22,
        scale: [2.6, 0.34, 2.2],
        base_color: [0.13, 0.15, 0.26],
        emissive: if complete {
            [0.04, 0.08, 0.12]
        } else {
            [0.01, 0.01, 0.025]
        },
    });
    out.push(GardenObject {
        role: GardenRole::FarIsland,
        shape: GardenShape::Cone,
        position: [0.0, -0.95, -5.2],
        rotation_euler_y: -0.22,
        scale: [2.15, -1.08, 1.85],
        base_color: [0.08, 0.10, 0.18],
        emissive: [0.0, 0.0, 0.0],
    });
    // Beacon orb on the far island: dormant initially, brightly lit when bridge is complete (s-983).
    out.push(GardenObject {
        role: GardenRole::FarBeacon,
        shape: GardenShape::Sphere,
        position: [0.0, if complete { 0.44 } else { 0.32 }, -5.2],
        rotation_euler_y: 0.0,
        scale: if complete {
            [0.60, 0.60, 0.60]
        } else {
            [0.42, 0.42, 0.42]
        },
        base_color: if complete {
            [0.95, 0.99, 1.0]
        } else {
            [0.36, 0.38, 0.58]
        },
        emissive: if complete {
            [0.78, 0.92, 1.0]
        } else {
            [0.06, 0.08, 0.16]
        },
    });
    // Distinct static completion halo on the far island so completion is unmistakable even under reduced motion.
    if complete {
        out.push(GardenObject {
            role: GardenRole::FarBeaconHalo,
            shape: GardenShape::Cube,
            position: [0.0, 0.02, -5.2],
            rotation_euler_y: -0.22,
            scale: [1.35, 0.06, 1.35],
            base_color: [0.68, 0.98, 0.96],
            emissive: [0.48, 0.84, 0.88],
        });
    }
}

/// Build the onboarding garden object list for a specific [`GardenVisualState`].
pub fn build_garden_objects_for_state(visual: GardenVisualState) -> Vec<GardenObject> {
    let mut out = Vec::with_capacity(MAX_GARDEN_OBJECTS);
    fill_garden_objects(&mut out, visual);
    out
}

/// Build the default idle minimal onboarding garden object list.
pub fn build_minimal_garden_objects() -> Vec<GardenObject> {
    build_garden_objects_for_state(GardenVisualState::default())
}
