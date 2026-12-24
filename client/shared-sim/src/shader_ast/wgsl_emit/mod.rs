//! Deterministic WGSL code generation and 16-byte uniform layout emitter for
//! validated [`super::ShaderGraph`] IR (s-1049).
//!
//! Guarantees:
//! - Pure Rust (`#![forbid(unsafe_code)]`), zero external crates, 100% deterministic output.
//! - Rejects invalid, cyclic, quarantined, over-budget, or `SurfaceOut`-less graphs fail-closed
//!   before emitting any WGSL.
//! - Preserves `@group(0)` (`Uniforms` + `epoch_out`) and `@group(2)` (`FrameLights`) contracts
//!   verbatim with PBS / Toon pipelines, and emits a 16-byte-aligned `@group(1)` layout.
//! - Places all `textureSample` calls in uniform control flow strictly before `discard`, and
//!   defends outputs against NaN / Inf via `sanitize_f32` / `sanitize_vec3` / `aces_tonemap`.
//!
//! Non-guarantees:
//! - Direct execution of raw user-authored WGSL strings.
//! - Async GPU PSO compilation or caching (see `client/app/src/material/async_pso.rs`).

#![forbid(unsafe_code)]

mod body;
mod layout;
mod ports;
mod preamble;

#[cfg(test)]
mod tests;

use std::collections::BTreeSet;

use crate::scene_store::ComponentId;

use super::budget::{
    MAX_SHADER_NODES, MAX_SHADER_PARAMS, MAX_SHADER_SAMPLES, MAX_SHADER_TEX_SLOTS,
};
use super::graph::ShaderGraph;
use super::schema::is_valid_shader_ident;

pub use layout::{ShaderUniformField, ShaderUniformLayout};

/// Structured fail-closed error returned by [`emit_wgsl`] before any GPU compilation occurs.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum WgslEmitError {
    /// Input [`ShaderGraph`] failed validation, contained a cycle, or had quarantined nodes.
    InvalidGraph {
        error_count: usize,
        cycle_count: usize,
        quarantined_count: usize,
    },
    /// Graph lacks an enabled `SurfaceOut` node reachable in `topo_order`.
    MissingSurfaceOutput,
    /// Graph exceeded hard resource budgets (defensive check for manually constructed IR).
    BudgetExceeded,
    /// An active node referenced a missing or unresolved upstream `ComponentId`.
    UnresolvedNode {
        node_id: ComponentId,
        referenced_id: ComponentId,
    },
    /// A `Param*` node was missing from [`ShaderUniformLayout`].
    UnresolvedParam { node_id: ComponentId, name: String },
    /// A `Const` node contained a non-finite floating-point value.
    NonFiniteConstant { node_id: ComponentId },
    /// An `ExtractChannel` node carried an out-of-range channel index (`>= 4`).
    InvalidChannel { node_id: ComponentId, channel: u32 },
}

/// Deterministic WGSL codegen artifact produced by [`emit_wgsl`].
#[derive(Clone, Debug, PartialEq)]
pub struct EmittedWgsl {
    /// Complete WGSL source containing `vs_main` and `fs_main`.
    pub wgsl: String,
    /// Verified 16-byte-aligned `@group(1)` parameter uniform layout.
    pub layout: ShaderUniformLayout,
    /// Number of declared `@group(1)` texture slots (`0..=MAX_SHADER_TEX_SLOTS`).
    pub texture_slot_count: usize,
}

/// Emit deterministic, uniform-control-flow-safe WGSL and [`ShaderUniformLayout`] from a
/// validated [`ShaderGraph`] (fail-closed on any invalid IR).
pub fn emit_wgsl(graph: &ShaderGraph) -> Result<EmittedWgsl, WgslEmitError> {
    if !graph.is_valid() {
        return Err(WgslEmitError::InvalidGraph {
            error_count: graph.errors.len(),
            cycle_count: graph.cycle_nodes.len(),
            quarantined_count: graph.quarantined_nodes.len(),
        });
    }
    if graph.nodes.len() > MAX_SHADER_NODES
        || graph.sample_count > MAX_SHADER_SAMPLES
        || graph.param_schema.params.len() > MAX_SHADER_PARAMS
        || graph.param_schema.textures.len() > MAX_SHADER_TEX_SLOTS
    {
        return Err(WgslEmitError::BudgetExceeded);
    }
    validate_schema_invariants(graph)?;
    let Some(surface_idx) = graph.surface_output_idx else {
        return Err(WgslEmitError::MissingSurfaceOutput);
    };
    if !graph.topo_order.contains(&surface_idx) {
        return Err(WgslEmitError::MissingSurfaceOutput);
    }

    let layout = ShaderUniformLayout::from_schema(&graph.param_schema);
    let mut wgsl = String::with_capacity(
        preamble::WGSL_PREAMBLE_GROUPS_0_AND_2.len()
            + preamble::WGSL_PREAMBLE_HELPERS_AND_VS.len()
            + 2048,
    );
    wgsl.push_str(preamble::WGSL_PREAMBLE_GROUPS_0_AND_2);
    body::write_group1_bindings(graph, &layout, &mut wgsl);
    wgsl.push_str(preamble::WGSL_PREAMBLE_HELPERS_AND_VS);
    body::write_fragment_body(graph, &layout, &mut wgsl)?;

    Ok(EmittedWgsl {
        wgsl,
        layout,
        texture_slot_count: graph.param_schema.textures.len(),
    })
}

/// Defensive invariant check on `graph.param_schema` so manually constructed IR cannot emit
/// invalid identifiers, duplicate bindings, out-of-range texture slots, or unsorted params.
fn validate_schema_invariants(graph: &ShaderGraph) -> Result<(), WgslEmitError> {
    let mut prev_name: Option<&str> = None;
    for param in &graph.param_schema.params {
        if !is_valid_shader_ident(&param.name) {
            return Err(WgslEmitError::InvalidGraph {
                error_count: 1,
                cycle_count: 0,
                quarantined_count: 0,
            });
        }
        if let Some(prev) = prev_name {
            if param.name.as_str() <= prev {
                return Err(WgslEmitError::InvalidGraph {
                    error_count: 1,
                    cycle_count: 0,
                    quarantined_count: 0,
                });
            }
        }
        prev_name = Some(param.name.as_str());
    }

    let mut seen_slots: BTreeSet<u32> = BTreeSet::new();
    for tex in &graph.param_schema.textures {
        if !is_valid_shader_ident(&tex.name)
            || (tex.tex_slot as usize) >= MAX_SHADER_TEX_SLOTS
            || !seen_slots.insert(tex.tex_slot)
        {
            return Err(WgslEmitError::InvalidGraph {
                error_count: 1,
                cycle_count: 0,
                quarantined_count: 0,
            });
        }
    }
    Ok(())
}
