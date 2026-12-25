//! naga validation + layout helpers for [`super::shaders::INTERP_WGSL`] (s-1122).

use crate::sync::epoch_view::GpuEpochRow;

use super::shaders::INTERP_WGSL;

/// Compute entry in `interp.wgsl`.
pub const INTERP_ENTRY_POINT: &str = "cs_interpolate_entities";

/// Parse + validate `interp.wgsl` with wgpu's re-exported naga (no new dependency).
pub fn validate_interp_wgsl() -> Result<(), String> {
    let module = wgpu::naga::front::wgsl::parse_str(INTERP_WGSL).map_err(|e| e.to_string())?;
    let entry = module
        .entry_points
        .iter()
        .find(|ep| ep.name == INTERP_ENTRY_POINT);
    if entry.is_none() {
        return Err(format!("missing entry point {INTERP_ENTRY_POINT}"));
    }
    let mut validator = wgpu::naga::valid::Validator::new(
        wgpu::naga::valid::ValidationFlags::all(),
        wgpu::naga::valid::Capabilities::all(),
    );
    validator.validate(&module).map_err(|e| e.to_string())?;
    Ok(())
}

/// CPU-side byte size of one `SimFace` GPU row (`GpuEpochRow`).
pub fn gpu_face_row_bytes() -> usize {
    std::mem::size_of::<GpuEpochRow>()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn interp_wgsl_naga_validates() {
        let res = validate_interp_wgsl();
        assert!(res.is_ok(), "interp.wgsl must parse under naga: {res:?}");
    }

    #[test]
    fn interp_wgsl_mentions_sim_face_layout_contract() {
        assert!(INTERP_WGSL.contains("SimFaceRow"));
        assert!(INTERP_WGSL.contains("teleport"));
        assert!(INTERP_WGSL.contains("cell_rel_offset"));
        assert!(INTERP_WGSL.contains(INTERP_ENTRY_POINT));
        assert!(INTERP_WGSL.contains("@compute"));
        assert_eq!(gpu_face_row_bytes(), 48);

        let module = match wgpu::naga::front::wgsl::parse_str(INTERP_WGSL) {
            Ok(m) => m,
            Err(e) => panic!("parse_str failed: {e}"),
        };
        let mut row_span = None;
        let mut uniform_span = None;
        for (_, ty) in module.types.iter() {
            if let wgpu::naga::TypeInner::Struct { span, .. } = ty.inner {
                match ty.name.as_deref() {
                    Some("SimFaceRow") => row_span = Some(span),
                    Some("InterpUniforms") => uniform_span = Some(span),
                    _ => {}
                }
            }
        }
        assert_eq!(row_span, Some(48), "WGSL SimFaceRow must be 48 bytes");
        assert_eq!(
            uniform_span,
            Some(32),
            "WGSL InterpUniforms must be 32 bytes (no vec3<u32> align-16 inflation)"
        );
    }
}
