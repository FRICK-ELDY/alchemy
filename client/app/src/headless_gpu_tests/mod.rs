//! Headless offscreen `wgpu` rendering regression tests (s-1095).
//!
//! Guarantees:
//! - Runs without any OS window or WSI surface using an offscreen `wgpu::Texture` color target
//!   (`Rgba8UnormSrgb` + `Depth32Float`) and CPU pixel readback (`COPY_SRC` → `MAP_READ`).
//! - Covers 4 production rendering families end-to-end:
//!   1. `shader_toon.wgsl` (lilToon core, 9 static `(RenderMode, CullMode)` variants, Outline,
//!      Cutout/Transparent alpha modes, NaN-sanitized input, and fail-closed broken shader).
//!   2. Dual-AST emitted WGSL (`s-1049` / `s-1050`: live pipeline creation, offscreen draw,
//!      zero-PSO-rebuild dynamic parameter update, and fail-closed broken shader).
//!   3. `gateway_scene` (onboarding Alchemy Garden sky + simple shapes, bridge completion delta,
//!      and hidden-phase 0-draw gate).
//!   4. `SpatialLensGpu` / UIX primitives (`OutlinedArc` annular sector geometry, `RoundedBox`,
//!      `FlatRect`).
//! - Fails closed when no compatible GPU/software adapter is available or when `wgpu` reports
//!   any `Validation` error.
//!
//! Non-guarantees:
//! - Hardware GPU performance benchmarking, 90Hz VR frame pacing, or 1-ULP exact pixel equality
//!   across distinct software/hardware rasterizers.

#![forbid(unsafe_code)]

mod dual_ast_tests;
mod gateway_scene_tests;
mod harness;
mod skinned_tests;
mod spatial_lens_tests;
mod toon_tests;
