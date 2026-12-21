//! Offline `wgpu::naga` WGSL parse + validation helpers for `dual_editor` shaders (s-913).

#![forbid(unsafe_code)]

use super::super::shaders::{
    card_wgsl, label_wgsl, wire_wgsl, FS_CARD, FS_LABEL, FS_WIRE, VS_CARD, VS_LABEL, VS_WIRE,
};

#[cfg_attr(not(test), allow(dead_code))]
pub fn validate_card_wgsl() -> Result<(), String> {
    validate_wgsl_entries(card_wgsl(), &[VS_CARD, FS_CARD])
}

#[cfg_attr(not(test), allow(dead_code))]
pub fn validate_wire_wgsl() -> Result<(), String> {
    validate_wgsl_entries(wire_wgsl(), &[VS_WIRE, FS_WIRE])
}

#[cfg_attr(not(test), allow(dead_code))]
pub fn validate_label_wgsl() -> Result<(), String> {
    validate_wgsl_entries(label_wgsl(), &[VS_LABEL, FS_LABEL])
}

#[cfg_attr(not(test), allow(dead_code))]
fn validate_wgsl_entries(source: &str, entries: &[&str]) -> Result<(), String> {
    let module = wgpu::naga::front::wgsl::parse_str(source).map_err(|e| e.to_string())?;
    for &name in entries {
        if !module.entry_points.iter().any(|ep| ep.name == name) {
            return Err(format!("missing WGSL entry point `{name}`"));
        }
    }
    let mut validator = wgpu::naga::valid::Validator::new(
        wgpu::naga::valid::ValidationFlags::all(),
        wgpu::naga::valid::Capabilities::all(),
    );
    validator.validate(&module).map_err(|e| e.to_string())?;
    Ok(())
}
