//! Bundled optional scenery asset generation, strict validation, and missing-asset tolerance (s-985).
//!
//! Guarantees:
//! - Generates all optional scenery data (sky gradient, distant silhouettes, particles) solely from
//!   client-bundled constants and bundled primitive shapes — zero network calls, zero disk I/O,
//!   zero external dependencies.
//! - Validates every field for finiteness, valid color/scale bounds, and fixed capacity ceilings so
//!   missing or corrupt stages degrade cleanly to `None` without affecting the minimal garden.
//!
//! Non-guarantees:
//! - External GLB/texture downloads or runtime shader compilation from disk.

#![forbid(unsafe_code)]

use bytemuck::{Pod, Zeroable};

use super::super::scene::{GardenObject, GardenRole, GardenShape};
use super::quality::{SceneryStage, MAX_DISTANT_OBJECTS, MAX_PARTICLES};

/// GPU-ready sky gradient parameters (48 bytes, 16-byte aligned).
#[repr(C)]
#[derive(Clone, Copy, Debug, PartialEq, Pod, Zeroable)]
pub struct SkyGradientParams {
    /// `0.0` = minimal static dawn sky, `1.0` = enhanced multi-band dawn gradient.
    pub richness: f32,
    /// Elapsed animation time in seconds (`0.0` in minimal static mode).
    pub time_sec: f32,
    /// Subtle vertical shift of the horizon glow band.
    pub horizon_shift: f32,
    /// Dawn horizon glow intensity multiplier.
    pub glow_strength: f32,
    /// Linear RGB aurora / dawn veil tint (`a` unused, `1.0`).
    pub aurora_color: [f32; 4],
    /// Linear RGB upper-sky tint (`a` unused, `1.0`).
    pub zenith_tint: [f32; 4],
}

impl SkyGradientParams {
    /// Minimal static sky parameters (matches s-981 baseline exactly).
    pub const MINIMAL_STATIC: Self = Self {
        richness: 0.0,
        time_sec: 0.0,
        horizon_shift: 0.0,
        glow_strength: 0.08,
        aurora_color: [0.35, 0.22, 0.48, 1.0],
        zenith_tint: [0.05, 0.04, 0.13, 1.0],
    };

    /// Validate all fields are finite and within safe visual bounds.
    pub fn is_valid(&self) -> bool {
        self.richness.is_finite()
            && (0.0..=1.0).contains(&self.richness)
            && self.time_sec.is_finite()
            && self.horizon_shift.is_finite()
            && (-0.25..=0.25).contains(&self.horizon_shift)
            && self.glow_strength.is_finite()
            && (0.0..=1.0).contains(&self.glow_strength)
            && self
                .aurora_color
                .iter()
                .all(|v| v.is_finite() && (0.0..=1.0).contains(v))
            && self
                .zenith_tint
                .iter()
                .all(|v| v.is_finite() && (0.0..=1.0).contains(v))
    }
}

/// GPU-ready instanced dawn particle record (48 bytes, 16-byte aligned).
#[repr(C)]
#[derive(Clone, Copy, Debug, PartialEq, Pod, Zeroable)]
pub struct ParticleInstanceGpu {
    /// `xyz` = world anchor position, `w` = billboard quad radius in world units.
    pub base_pos_size: [f32; 4],
    /// `x` = vertical drift amplitude, `y` = drift angular speed, `z` = phase, `w` = twinkle speed.
    pub drift_phase: [f32; 4],
    /// Linear RGB color + base alpha (`0.0..=1.0`).
    pub color_alpha: [f32; 4],
}

impl ParticleInstanceGpu {
    /// Validate finiteness and safe size/alpha bounds.
    pub fn is_valid(&self) -> bool {
        self.base_pos_size.iter().all(|v| v.is_finite())
            && self.base_pos_size[3] > 0.001
            && self.base_pos_size[3] <= 1.0
            && self.drift_phase.iter().all(|v| v.is_finite())
            && self
                .color_alpha
                .iter()
                .all(|v| v.is_finite() && (0.0..=1.0).contains(v))
    }
}

/// Prepared CPU payload for a single optional scenery stage.
#[derive(Clone, Debug)]
pub enum SceneryStageData {
    SkyGradient(SkyGradientParams),
    DistantScenery(Vec<GardenObject>),
    Particles(Vec<ParticleInstanceGpu>),
}

impl SceneryStageData {
    /// Stage discriminant matching this payload.
    #[inline]
    pub const fn stage(&self) -> SceneryStage {
        match self {
            Self::SkyGradient(_) => SceneryStage::SkyGradient,
            Self::DistantScenery(_) => SceneryStage::DistantScenery,
            Self::Particles(_) => SceneryStage::Particles,
        }
    }

    /// Total estimated resident bytes (CPU staging + GPU committed buffers) for this stage payload.
    pub fn total_resident_bytes(
        &self,
        distant_gpu_stride: usize,
        particle_gpu_stride: usize,
    ) -> usize {
        match self {
            Self::SkyGradient(_) => std::mem::size_of::<SkyGradientParams>(),
            Self::DistantScenery(objs) => {
                objs.len() * (std::mem::size_of::<GardenObject>() + distant_gpu_stride)
            }
            Self::Particles(parts) => {
                parts.len() * (std::mem::size_of::<ParticleInstanceGpu>() + particle_gpu_stride)
            }
        }
    }
}

/// Source abstraction allowing tests to inject missing, corrupt, or delayed stages without
/// touching production bundled data.
pub trait SceneryAssetSource: Send + Sync + 'static {
    /// Prepare the CPU payload for `stage`. Returning `None` simulates a missing/unavailable asset.
    fn load_stage(&self, stage: SceneryStage) -> Option<SceneryStageData>;
}

/// Default client-bundled optional scenery source (zero network, zero disk I/O).
#[derive(Clone, Copy, Debug, Default)]
pub struct BundledScenerySource;

impl SceneryAssetSource for BundledScenerySource {
    fn load_stage(&self, stage: SceneryStage) -> Option<SceneryStageData> {
        match stage {
            SceneryStage::SkyGradient => {
                Some(SceneryStageData::SkyGradient(bundled_sky_gradient()))
            }
            SceneryStage::DistantScenery => {
                Some(SceneryStageData::DistantScenery(bundled_distant_scenery()))
            }
            SceneryStage::Particles => Some(SceneryStageData::Particles(bundled_particles())),
        }
    }
}

/// Validate a prepared stage payload fail-closed. Returns `None` if empty, non-finite, or invalid.
pub fn validate_stage_data(
    stage: SceneryStage,
    data: SceneryStageData,
) -> Option<SceneryStageData> {
    if data.stage() != stage {
        return None;
    }
    match data {
        SceneryStageData::SkyGradient(params) => {
            if params.is_valid() {
                Some(SceneryStageData::SkyGradient(params))
            } else {
                None
            }
        }
        SceneryStageData::DistantScenery(mut objs) => {
            objs.retain(is_valid_distant_object);
            if objs.is_empty() {
                return None;
            }
            if objs.len() > MAX_DISTANT_OBJECTS {
                objs.truncate(MAX_DISTANT_OBJECTS);
            }
            Some(SceneryStageData::DistantScenery(objs))
        }
        SceneryStageData::Particles(mut parts) => {
            parts.retain(ParticleInstanceGpu::is_valid);
            if parts.is_empty() {
                return None;
            }
            if parts.len() > MAX_PARTICLES {
                parts.truncate(MAX_PARTICLES);
            }
            Some(SceneryStageData::Particles(parts))
        }
    }
}

fn is_valid_distant_object(obj: &GardenObject) -> bool {
    obj.position.iter().all(|v| v.is_finite())
        && obj.rotation_euler_y.is_finite()
        && obj.scale.iter().all(|v| v.is_finite() && v.abs() > 1e-4)
        && obj
            .base_color
            .iter()
            .all(|v| v.is_finite() && (0.0..=1.0).contains(v))
        && obj
            .emissive
            .iter()
            .all(|v| v.is_finite() && (0.0..=1.0).contains(v))
        && obj.model_matrix().is_finite()
        && obj.normal_matrix().is_finite()
}

/// Bundled Stage 1 payload: multi-layered dawn sky gradient parameters.
pub fn bundled_sky_gradient() -> SkyGradientParams {
    SkyGradientParams {
        richness: 1.0,
        time_sec: 0.0,
        horizon_shift: 0.03,
        glow_strength: 0.19,
        aurora_color: [0.46, 0.30, 0.68, 1.0],
        zenith_tint: [0.06, 0.05, 0.18, 1.0],
    }
}

/// Bundled Stage 2 payload: distant floating island silhouettes and crystalline horizon spires.
/// Positioned far behind the interactive crystal/bridge (`z <= -10.5`) so they never occlude or
/// interfere with interactive hit-testing.
pub fn bundled_distant_scenery() -> Vec<GardenObject> {
    struct DistantSpec {
        shape: GardenShape,
        position: [f32; 3],
        rotation_euler_y: f32,
        scale: [f32; 3],
        base_color: [f32; 3],
        emissive: [f32; 3],
    }

    let mut out = Vec::with_capacity(MAX_DISTANT_OBJECTS);
    let specs: [DistantSpec; 12] = [
        // Left distant floating archipelago (top + under-spire)
        DistantSpec {
            shape: GardenShape::Cube,
            position: [-9.2, 0.35, -13.5],
            rotation_euler_y: 0.32,
            scale: [4.2, 0.42, 3.0],
            base_color: [0.10, 0.11, 0.22],
            emissive: [0.02, 0.03, 0.07],
        },
        DistantSpec {
            shape: GardenShape::Cone,
            position: [-9.2, -1.05, -13.5],
            rotation_euler_y: 0.32,
            scale: [3.4, -2.4, 2.5],
            base_color: [0.07, 0.08, 0.17],
            emissive: [0.01, 0.01, 0.03],
        },
        // Right distant floating archipelago (top + under-spire)
        DistantSpec {
            shape: GardenShape::Cube,
            position: [10.0, 0.75, -15.0],
            rotation_euler_y: -0.28,
            scale: [4.6, 0.44, 3.2],
            base_color: [0.11, 0.12, 0.24],
            emissive: [0.03, 0.03, 0.08],
        },
        DistantSpec {
            shape: GardenShape::Cone,
            position: [10.0, -0.80, -15.0],
            rotation_euler_y: -0.28,
            scale: [3.7, -2.6, 2.7],
            base_color: [0.07, 0.08, 0.18],
            emissive: [0.01, 0.01, 0.03],
        },
        // Far horizon monolith spires framing the dawn glow
        DistantSpec {
            shape: GardenShape::Octahedron,
            position: [-5.6, 1.55, -19.5],
            rotation_euler_y: 0.40,
            scale: [1.3, 3.4, 1.3],
            base_color: [0.14, 0.13, 0.28],
            emissive: [0.06, 0.05, 0.14],
        },
        DistantSpec {
            shape: GardenShape::Octahedron,
            position: [6.4, 1.90, -21.0],
            rotation_euler_y: -0.35,
            scale: [1.5, 3.8, 1.5],
            base_color: [0.15, 0.14, 0.30],
            emissive: [0.07, 0.06, 0.16],
        },
        // High drifting cloud-shelf bands (low-contrast, soft silhouette)
        DistantSpec {
            shape: GardenShape::Cube,
            position: [-13.5, 3.6, -24.0],
            rotation_euler_y: 0.10,
            scale: [6.4, 0.28, 1.6],
            base_color: [0.16, 0.13, 0.29],
            emissive: [0.05, 0.04, 0.11],
        },
        DistantSpec {
            shape: GardenShape::Cube,
            position: [12.8, 4.1, -26.0],
            rotation_euler_y: -0.12,
            scale: [7.0, 0.30, 1.8],
            base_color: [0.17, 0.14, 0.30],
            emissive: [0.06, 0.04, 0.12],
        },
        // Far center-left / center-right stepping stones on the horizon
        DistantSpec {
            shape: GardenShape::Cube,
            position: [-3.8, -0.55, -11.5],
            rotation_euler_y: 0.20,
            scale: [1.6, 0.24, 1.4],
            base_color: [0.11, 0.13, 0.25],
            emissive: [0.03, 0.05, 0.10],
        },
        DistantSpec {
            shape: GardenShape::Cube,
            position: [4.1, -0.35, -12.2],
            rotation_euler_y: -0.22,
            scale: [1.8, 0.24, 1.4],
            base_color: [0.11, 0.13, 0.25],
            emissive: [0.03, 0.05, 0.10],
        },
        // Distant glowing crystal lanterns on the twin archipelagos
        DistantSpec {
            shape: GardenShape::Octahedron,
            position: [-8.4, 1.25, -13.1],
            rotation_euler_y: 0.55,
            scale: [0.42, 0.72, 0.42],
            base_color: [0.42, 0.64, 0.92],
            emissive: [0.24, 0.40, 0.68],
        },
        DistantSpec {
            shape: GardenShape::Octahedron,
            position: [9.1, 1.70, -14.6],
            rotation_euler_y: -0.45,
            scale: [0.46, 0.78, 0.46],
            base_color: [0.54, 0.46, 0.94],
            emissive: [0.30, 0.24, 0.66],
        },
    ];

    for spec in specs {
        out.push(GardenObject {
            role: GardenRole::DistantScenery,
            shape: spec.shape,
            position: spec.position,
            rotation_euler_y: spec.rotation_euler_y,
            scale: spec.scale,
            base_color: spec.base_color,
            emissive: spec.emissive,
        });
    }
    out
}

/// Bundled Stage 3 payload: deterministic field of gently drifting dawn light particles.
pub fn bundled_particles() -> Vec<ParticleInstanceGpu> {
    let mut out = Vec::with_capacity(MAX_PARTICLES);
    let count = MAX_PARTICLES;
    for i in 0..count {
        let fi = i as f32;
        // Golden-ratio quasi-random sequence for even spatial distribution without RNG dependency.
        let u = (fi * 0.618_034).fract();
        let v = (fi * 0.381_966 + 0.17).fract();
        let w = (fi * 0.754_877 + 0.31).fract();

        let x = (u - 0.5) * 14.0;
        let y = 0.25 + v * 3.8;
        let z = -1.5 - w * 14.5;
        let size = 0.035 + (i % 4) as f32 * 0.014;

        let drift_amp = 0.08 + (i % 5) as f32 * 0.03;
        let drift_speed = 0.45 + (i % 7) as f32 * 0.11;
        let phase = fi * 1.13;
        let twinkle_speed = 0.8 + (i % 6) as f32 * 0.22;

        // Alternate soft cyan-lavender dawn motes.
        let color = if i % 3 == 0 {
            [0.64, 0.88, 1.0, 0.68]
        } else if i % 3 == 1 {
            [0.78, 0.62, 1.0, 0.62]
        } else {
            [0.92, 0.76, 0.96, 0.54]
        };

        out.push(ParticleInstanceGpu {
            base_pos_size: [x, y, z, size],
            drift_phase: [drift_amp, drift_speed, phase, twinkle_speed],
            color_alpha: color,
        });
    }
    out
}
