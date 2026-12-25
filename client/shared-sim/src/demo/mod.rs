//! Default room scene mirror of Elixir `World.DemoScene` (x0030 / x0079 / s-773 / s-808 / s-810).
//!
//! Guarantees:
//! - [`demo_scene_entries`] mirrors `World.DemoScene.build()["entries"]` bit-for-bit so the
//!   shared ManifestSeal BLAKE3 vector in [`alchemy_protocol::demo_scene_vector`] stays identical.
//! - The 10 demo boxes (`entity_id = 10..=19`) carry `half_extent = 0.0, flags = 0` on
//!   `SceneEntry`; shape, material, collider, grab, and AVBD rigid-body dynamics are authored
//!   via first-class components mirrored by [`seed_demo_scene_components`].
//! - Entity `20` ([`DEMO_LIGHT_ENTITY_ID`]) is a transform-only node carrying the primary
//!   Directional `Light` component (`component_id = 2001`), whose world rotation drives
//!   `FrameLights` sun direction.
//! - Entity `21` ([`DEMO_FLOOR_ENTITY_ID`]) is a procedural `QuadMesh` ground plane (`40m × 40m`,
//!   `QuadMesh` + `Material` + `MeshRenderer`, s-812) replacing the legacy hardcoded `SceneGpu` floor.
//!
//! Non-guarantees:
//! - Runtime edits after room create, or migration of previously persisted rooms.
//!
//! Color literals use `f32` (not `f64 as f32`) so they match the
//! JSON → `manifest-seal-hash` path that world uses for the shared vector.

use crate::DEFAULT_BOX_HALF_EXTENT;
use alchemy_protocol::{
    normalize_scene_entry_trs, SceneEntry, ENTITY_QUAT_IDENTITY, ENTITY_SCALE_ONE,
    USER_ROOT_ENTITY_FIRST,
};

/// Coin / primary mesh entity id in DemoScene.
pub const DEMO_MESH_ENTITY_ID: u32 = 1;

/// First grabbable box entity id; boxes are `DEMO_BOX_ENTITY_BASE + 0..8` → 10..=18.
pub const DEMO_BOX_ENTITY_BASE: u32 = 10;

/// Primary Directional Light entity id in DemoScene (s-810).
pub const DEMO_LIGHT_ENTITY_ID: u32 = 20;

/// Procedural ground QuadMesh entity id in DemoScene (s-812).
pub const DEMO_FLOOR_ENTITY_ID: u32 = 21;

/// Default ground QuadMesh full width & depth in meters (`40m × 40m` → `[-20, +20]` · s-812).
pub const DEMO_FLOOR_SPAN_M: f32 = 40.0;

/// Standing avatar preview PlanarMirror entity id in DemoScene.
pub const DEMO_MIRROR_ENTITY_ID: u32 = 22;

/// Default standing mirror QuadMesh width in meters (`2.2m`).
pub const DEMO_MIRROR_WIDTH_M: f32 = 2.2;

/// Default standing mirror QuadMesh height (`QuadMesh.depth`) in meters (`2.5m`).
pub const DEMO_MIRROR_HEIGHT_M: f32 = 2.5;

/// Coin blake3 hex used by DemoScene (assets fixture).
pub const DEMO_COIN_BLAKE3: &str =
    "fa24848fa7b971718ce6e8dc9bd2d211808fd64e4ddf555feb66d4f82ee1e72a";

/// 45° yaw (xyzw) for center grabbable box.
///
/// Do **not** paste Elixir `@yaw45_*` decimals — Jason→serde differs by 1 ULP.
/// Regen prints paste-ready lines via `demo-scene-vector-yaw-bits`
/// (`mix run world-server/scripts/regen_demo_scene_vector.exs`).
const YAW45_QY: f64 = f64::from_bits(0x3fd8_7de2_a6ae_a963);
const YAW45_QW: f64 = f64::from_bits(0x3fed_906b_cf32_8d47);

/// Default Directional Light rotation (xyzw): rotates `+Y` onto `normalize(0.45, 0.85, 0.35)`,
/// matching `WorldLightsUniform::default().dir_direction` (s-810).
const LIGHT_QX: f64 = f64::from_bits(0x3fc6_e088_68a4_0425);
const LIGHT_QZ: f64 = f64::from_bits(0xbfcd_69d3_f440_979d);
const LIGHT_QW: f64 = f64::from_bits(0x3fee_9d30_6b8c_5c5c);

/// Standing mirror rotation (`+90°` around `+X`): rotates QuadMesh `+Y` normal onto world `+Z`.
const MIRROR_QX: f64 = std::f64::consts::FRAC_1_SQRT_2;
const MIRROR_QW: f64 = std::f64::consts::FRAC_1_SQRT_2;

/// Rust mirror of `World.DemoScene.build()["entries"]` (x0027 / x002c / x004d / x0079).
///
/// Guarantees: entity ids, poses, TRS, tints, coin blake3, grabbable flags match Elixir.
/// Non-guarantees: UGC scenes; runtime edits after room create.
pub fn demo_scene_entries() -> Vec<SceneEntry> {
    let coin = {
        let mut e = SceneEntry {
            entity_id: DEMO_MESH_ENTITY_ID,
            blake3: DEMO_COIN_BLAKE3.into(),
            x: 0.0,
            y: 5.0,
            z: 0.0,
            half_extent: 0.0,
            flags: 0,
            r: 0.2,
            g: 0.9,
            b: 0.4,
            a: 1.0,
            qx: ENTITY_QUAT_IDENTITY[0],
            qy: ENTITY_QUAT_IDENTITY[1],
            qz: ENTITY_QUAT_IDENTITY[2],
            qw: ENTITY_QUAT_IDENTITY[3],
            sx: ENTITY_SCALE_ONE[0],
            sy: ENTITY_SCALE_ONE[1],
            sz: ENTITY_SCALE_ONE[2],
            parent_entity_id: 0,
        };
        normalize_scene_entry_trs(&mut e);
        e
    };

    // Spawn/color pairs — keep order identical to `World.DemoScene` `@user_roots`.
    let roots = [
        ((0.0, 1.6, 6.0), (0.4_f32, 0.7_f32, 1.0_f32)),
        ((1.5, 1.6, 6.0), (1.0_f32, 0.55_f32, 0.25_f32)),
        ((-1.5, 1.6, 6.0), (0.45_f32, 0.9_f32, 0.5_f32)),
        ((3.0, 1.6, 6.0), (0.9_f32, 0.45_f32, 0.85_f32)),
    ]
    .into_iter()
    .enumerate()
    .map(|(i, ((x, y, z), (r, g, b)))| {
        let mut e = SceneEntry {
            entity_id: USER_ROOT_ENTITY_FIRST + i as u32,
            blake3: String::new(),
            x,
            y,
            z,
            half_extent: 0.0,
            flags: 0,
            r,
            g,
            b,
            a: 1.0,
            qx: ENTITY_QUAT_IDENTITY[0],
            qy: ENTITY_QUAT_IDENTITY[1],
            qz: ENTITY_QUAT_IDENTITY[2],
            qw: ENTITY_QUAT_IDENTITY[3],
            sx: ENTITY_SCALE_ONE[0],
            sy: ENTITY_SCALE_ONE[1],
            sz: ENTITY_SCALE_ONE[2],
            parent_entity_id: 0,
        };
        normalize_scene_entry_trs(&mut e);
        e
    });

    // f32 palette — must match Jason/serde f32 parse of DemoScene floats (x0079).
    let palette: [(f32, f32, f32); 9] = [
        (0.90, 0.35, 0.30),
        (0.90, 0.60, 0.20),
        (0.85, 0.80, 0.25),
        (0.35, 0.75, 0.35),
        (0.25, 0.70, 0.75),
        (0.30, 0.45, 0.90),
        (0.55, 0.35, 0.85),
        (0.85, 0.35, 0.70),
        (0.70, 0.70, 0.75),
    ];
    let boxes = palette.into_iter().enumerate().map(|(i, (r, g, b))| {
        let row = (i / 3) as f64;
        let col = (i % 3) as f64;
        let (qx, qy, qz, qw, sx, sy, sz) = if i == 4 {
            (0.0, YAW45_QY, 0.0, YAW45_QW, 1.5, 1.0, 1.0)
        } else {
            (
                ENTITY_QUAT_IDENTITY[0],
                ENTITY_QUAT_IDENTITY[1],
                ENTITY_QUAT_IDENTITY[2],
                ENTITY_QUAT_IDENTITY[3],
                ENTITY_SCALE_ONE[0],
                ENTITY_SCALE_ONE[1],
                ENTITY_SCALE_ONE[2],
            )
        };
        let mut e = SceneEntry {
            entity_id: DEMO_BOX_ENTITY_BASE + i as u32,
            blake3: String::new(),
            x: (col - 1.0) * 0.8,
            y: f64::from(DEFAULT_BOX_HALF_EXTENT),
            z: 3.5 + (row - 1.0) * 0.8,
            half_extent: 0.0,
            flags: 0,
            r,
            g,
            b,
            a: 1.0,
            qx,
            qy,
            qz,
            qw,
            sx,
            sy,
            sz,
            parent_entity_id: 0,
        };
        normalize_scene_entry_trs(&mut e);
        e
    });

    // Static (non-physics / non-grabbable) procedural box for Inspector POS + Undo/Redo verification.
    let static_box = {
        let mut e = SceneEntry {
            entity_id: DEMO_BOX_ENTITY_BASE + 9,
            blake3: String::new(),
            x: 1.8,
            y: f64::from(DEFAULT_BOX_HALF_EXTENT),
            z: 3.5,
            half_extent: 0.0,
            flags: 0,
            r: 0.85,
            g: 0.85,
            b: 0.90,
            a: 1.0,
            qx: ENTITY_QUAT_IDENTITY[0],
            qy: ENTITY_QUAT_IDENTITY[1],
            qz: ENTITY_QUAT_IDENTITY[2],
            qw: ENTITY_QUAT_IDENTITY[3],
            sx: ENTITY_SCALE_ONE[0],
            sy: ENTITY_SCALE_ONE[1],
            sz: ENTITY_SCALE_ONE[2],
            parent_entity_id: 0,
        };
        normalize_scene_entry_trs(&mut e);
        e
    };

    // Primary Directional Light entity (s-810): rotation controls FrameLights dir_direction.
    let light = {
        let mut e = SceneEntry {
            entity_id: DEMO_LIGHT_ENTITY_ID,
            blake3: String::new(),
            x: 0.0,
            y: 6.0,
            z: 0.0,
            half_extent: 0.0,
            flags: 0,
            r: 1.0,
            g: 0.98,
            b: 0.94,
            a: 1.0,
            qx: LIGHT_QX,
            qy: 0.0,
            qz: LIGHT_QZ,
            qw: LIGHT_QW,
            sx: ENTITY_SCALE_ONE[0],
            sy: ENTITY_SCALE_ONE[1],
            sz: ENTITY_SCALE_ONE[2],
            parent_entity_id: 0,
        };
        normalize_scene_entry_trs(&mut e);
        e
    };

    // Procedural ground QuadMesh entity (s-812): replaces hardcoded SceneGpu floor.
    let floor = {
        let mut e = SceneEntry {
            entity_id: DEMO_FLOOR_ENTITY_ID,
            blake3: String::new(),
            x: 0.0,
            y: 0.0,
            z: 0.0,
            half_extent: 0.0,
            flags: 0,
            r: 0.22,
            g: 0.24,
            b: 0.28,
            a: 1.0,
            qx: ENTITY_QUAT_IDENTITY[0],
            qy: ENTITY_QUAT_IDENTITY[1],
            qz: ENTITY_QUAT_IDENTITY[2],
            qw: ENTITY_QUAT_IDENTITY[3],
            sx: ENTITY_SCALE_ONE[0],
            sy: ENTITY_SCALE_ONE[1],
            sz: ENTITY_SCALE_ONE[2],
            parent_entity_id: 0,
        };
        normalize_scene_entry_trs(&mut e);
        e
    };

    // Standing avatar preview PlanarMirror entity (local +Y rotated onto +Z).
    let mirror = {
        let mut e = SceneEntry {
            entity_id: DEMO_MIRROR_ENTITY_ID,
            blake3: String::new(),
            x: -2.4,
            y: 1.25,
            z: 3.0,
            half_extent: 0.0,
            flags: 0,
            r: 0.78,
            g: 0.82,
            b: 0.88,
            a: 1.0,
            qx: MIRROR_QX,
            qy: 0.0,
            qz: 0.0,
            qw: MIRROR_QW,
            sx: ENTITY_SCALE_ONE[0],
            sy: ENTITY_SCALE_ONE[1],
            sz: ENTITY_SCALE_ONE[2],
            parent_entity_id: 0,
        };
        normalize_scene_entry_trs(&mut e);
        e
    };

    std::iter::once(coin)
        .chain(roots)
        .chain(boxes)
        .chain(std::iter::once(static_box))
        .chain(std::iter::once(light))
        .chain(std::iter::once(floor))
        .chain(std::iter::once(mirror))
        .collect()
}

mod seed;
pub use seed::seed_demo_scene_components;

#[cfg(test)]
mod tests;
