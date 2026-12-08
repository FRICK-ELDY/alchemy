//! Embedded Tier-1 atlases + UV / metrics (baked by `build.rs`, ATM2).

use std::sync::OnceLock;

use crate::icon::IconId;

pub const ATLAS_SIZE: u32 = 512;
pub const CELL: u32 = 32;
pub const GRID: u32 = ATLAS_SIZE / CELL;
pub const CELL_PAD: u32 = 2;
pub const ASCII_BASE: u8 = 0x20;
pub const ASCII_COUNT: u32 = 95;
pub const ICON_BASE_SLOT: u32 = ASCII_COUNT;
pub const ICON_COUNT: u32 = 21;
pub const GLYPH_SLOT_COUNT: u32 = ASCII_COUNT + ICON_COUNT;

pub const RASTER_PX_THRESHOLD: f32 = 20.0;
pub const FLAG_RASTER: u8 = 1;
pub const MSDF_AA_HALF_WIDTH: f32 = 0.06;
pub const MSDF_AA_HALF_WIDTH_WGSL: &str = "0.06";

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AtlasKind {
    Msdf,
    Raster,
}

/// Per-slot metrics in em units (ATM2 bake).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct GlyphMetrics {
    pub advance_em: f32,
    /// Left of MSDF plane relative to pen (includes range pad).
    pub bearing_x_em: f32,
    /// Bottom of MSDF plane relative to baseline (y-up, includes range pad).
    pub bearing_y_em: f32,
    pub plane_w_em: f32,
    pub plane_h_em: f32,
    pub uv: [f32; 4],
    pub has_ink: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum ScriptClass {
    Ascii,
    CjkOrOther,
}

fn script_class(text: &str) -> ScriptClass {
    if text.is_ascii() {
        ScriptClass::Ascii
    } else {
        ScriptClass::CjkOrOther
    }
}

pub fn select_atlas(size_px: f32, text: &str) -> AtlasKind {
    match script_class(text) {
        ScriptClass::CjkOrOther => AtlasKind::Raster,
        ScriptClass::Ascii => {
            if size_px < RASTER_PX_THRESHOLD {
                AtlasKind::Raster
            } else {
                AtlasKind::Msdf
            }
        }
    }
}

struct MetricsFile {
    /// baseline = line_box_bottom + this * size (board y-up).
    baseline_from_line_bottom_em: f32,
    glyphs: &'static [GlyphMetrics],
}

static METRICS: OnceLock<MetricsFile> = OnceLock::new();
static MSDF: OnceLock<&'static [u8]> = OnceLock::new();
static RASTER: OnceLock<&'static [u8]> = OnceLock::new();

fn metrics_file() -> &'static MetricsFile {
    METRICS.get_or_init(|| {
        let raw = include_bytes!(concat!(env!("OUT_DIR"), "/glyph_metrics.bin"));
        assert!(raw.len() >= 16, "metrics header");
        assert_eq!(&raw[0..4], b"ATM2", "metrics magic ATM2");
        let baseline = f32::from_le_bytes(raw[4..8].try_into().unwrap());
        let count = u32::from_le_bytes(raw[8..12].try_into().unwrap()) as usize;
        assert_eq!(count, GLYPH_SLOT_COUNT as usize);
        const STRIDE: usize = 40;
        assert_eq!(raw.len(), 16 + count * STRIDE);
        let mut v = Vec::with_capacity(count);
        for i in 0..count {
            let o = 16 + i * STRIDE;
            let advance = f32::from_le_bytes(raw[o..o + 4].try_into().unwrap());
            let bx = f32::from_le_bytes(raw[o + 4..o + 8].try_into().unwrap());
            let by = f32::from_le_bytes(raw[o + 8..o + 12].try_into().unwrap());
            let pw = f32::from_le_bytes(raw[o + 12..o + 16].try_into().unwrap());
            let ph = f32::from_le_bytes(raw[o + 16..o + 20].try_into().unwrap());
            let u0 = f32::from_le_bytes(raw[o + 20..o + 24].try_into().unwrap());
            let v0 = f32::from_le_bytes(raw[o + 24..o + 28].try_into().unwrap());
            let u1 = f32::from_le_bytes(raw[o + 28..o + 32].try_into().unwrap());
            let v1 = f32::from_le_bytes(raw[o + 32..o + 36].try_into().unwrap());
            let ink = u32::from_le_bytes(raw[o + 36..o + 40].try_into().unwrap()) != 0;
            v.push(GlyphMetrics {
                advance_em: advance,
                bearing_x_em: bx,
                bearing_y_em: by,
                plane_w_em: pw,
                plane_h_em: ph,
                uv: [u0, v0, u1, v1],
                has_ink: ink,
            });
        }
        MetricsFile {
            baseline_from_line_bottom_em: baseline,
            glyphs: Box::leak(v.into_boxed_slice()),
        }
    })
}

pub fn baseline_from_line_bottom_em() -> f32 {
    metrics_file().baseline_from_line_bottom_em
}

pub fn msdf_atlas_rgba() -> &'static [u8] {
    MSDF.get_or_init(|| include_bytes!(concat!(env!("OUT_DIR"), "/msdf_atlas.bin")).as_slice())
}

pub fn raster_atlas_rgba() -> &'static [u8] {
    RASTER.get_or_init(|| include_bytes!(concat!(env!("OUT_DIR"), "/raster_atlas.bin")).as_slice())
}

#[inline]
pub fn metrics_for(slot: u32) -> Option<GlyphMetrics> {
    metrics_file().glyphs.get(slot as usize).copied()
}

#[inline]
pub fn uv_for_slot(slot: u32) -> [f32; 4] {
    metrics_for(slot)
        .map(|m| m.uv)
        .unwrap_or([0.0, 0.0, 0.0, 0.0])
}

#[inline]
pub fn uv_for_ascii(c: u8) -> Option<[f32; 4]> {
    if !(ASCII_BASE..=0x7E).contains(&c) {
        return None;
    }
    let slot = u32::from(c - ASCII_BASE);
    let m = metrics_for(slot)?;
    if c != b' ' && !m.has_ink {
        return None;
    }
    Some(m.uv)
}

#[inline]
pub fn uv_for_icon(id: IconId) -> [f32; 4] {
    uv_for_slot(id.slot())
}

#[inline]
pub fn glyph_payload(uv: [f32; 4]) -> [u32; 4] {
    [
        uv[0].to_bits(),
        uv[1].to_bits(),
        uv[2].to_bits(),
        uv[3].to_bits(),
    ]
}

pub fn atlas_size_wgsl_const() -> String {
    format!("const MSDF_ATLAS: f32 = {ATLAS_SIZE}.0;")
}
pub fn atlas_cell_wgsl_const() -> String {
    format!("const MSDF_CELL: f32 = {CELL}.0;")
}
pub fn atlas_pad_wgsl_const() -> String {
    format!("const MSDF_PAD: f32 = {CELL_PAD}.0;")
}
pub fn atlas_grid_wgsl_const() -> String {
    format!("const MSDF_GRID: u32 = {GRID}u;")
}
pub fn atlas_ascii_base_wgsl_const() -> String {
    format!("const MSDF_ASCII_BASE: u32 = 0x{ASCII_BASE:02x}u;")
}
pub fn atlas_aa_half_wgsl_const() -> String {
    format!("const MSDF_AA_HALF: f32 = {MSDF_AA_HALF_WIDTH_WGSL};")
}

/// DirectNumber code → ASCII: 0..9 digits, 10=`-`, 11=`.`.
#[inline]
pub fn direct_number_char(code: u32) -> u8 {
    match code {
        10 => b'-',
        11 => b'.',
        d => b'0'.saturating_add(d.min(9) as u8),
    }
}

/// ATM2 tight UV for a DirectNumber digit/sign code (same as [`uv_for_ascii`]).
#[inline]
pub fn direct_number_code_uv(code: u32) -> [f32; 4] {
    uv_for_ascii(direct_number_char(code)).unwrap_or([0.0, 0.0, 0.0, 0.0])
}

/// WGSL `array<vec4<f32>, 12>` body for DirectNumber (ATM2 tight UV, bake-synced).
pub fn direct_number_uv_array_wgsl() -> String {
    let mut lines = Vec::with_capacity(12);
    for code in 0..12u32 {
        let uv = direct_number_code_uv(code);
        lines.push(format!(
            "    vec4({:.8}, {:.8}, {:.8}, {:.8})",
            uv[0], uv[1], uv[2], uv[3]
        ));
    }
    lines.join(",\n")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn atlases_sized() {
        let n = (ATLAS_SIZE * ATLAS_SIZE * 4) as usize;
        assert_eq!(msdf_atlas_rgba().len(), n);
        assert_eq!(raster_atlas_rgba().len(), n);
        let m = metrics_for(u32::from(b'A' - ASCII_BASE)).expect("A");
        assert!(m.has_ink);
        assert!(m.plane_w_em > 0.0 && m.plane_h_em > 0.0);
        assert!(m.uv[2] > m.uv[0]);
        // Narrow 'i' plane should be narrower than wide 'W'.
        let i = metrics_for(u32::from(b'i' - ASCII_BASE)).unwrap();
        let w = metrics_for(u32::from(b'W' - ASCII_BASE)).unwrap();
        assert!(
            i.plane_w_em < w.plane_w_em,
            "i plane {} vs W {}",
            i.plane_w_em,
            w.plane_w_em
        );
    }

    #[test]
    fn select_atlas_threshold() {
        assert_eq!(select_atlas(12.0, "Hi"), AtlasKind::Raster);
        assert_eq!(select_atlas(24.0, "Hi"), AtlasKind::Msdf);
        assert_eq!(select_atlas(24.0, "日本語"), AtlasKind::Raster);
    }

    #[test]
    fn mic_icons_have_ink_in_lower_half() {
        // Regression: sd_mic_mode used min() on already-negated fields and clipped the
        // capsule to the arc/X overlap (only the top arch baked).
        let atlas = raster_atlas_rgba();
        let count_ink = |slot: u32, y0: u32, y1: u32| -> u32 {
            let col = slot % GRID;
            let row = slot / GRID;
            let col0 = col * CELL;
            let row0 = row * CELL;
            let mut n = 0u32;
            for y in y0..y1 {
                for x in CELL_PAD..(CELL - CELL_PAD) {
                    let i = ((row0 + y) * ATLAS_SIZE + (col0 + x)) * 4;
                    if atlas[i as usize] > 32 {
                        n += 1;
                    }
                }
            }
            n
        };
        for id in [
            IconId::MicMute,
            IconId::MicWhisper,
            IconId::MicNormal,
            IconId::MicShout,
            IconId::MicBroadcast,
        ] {
            let slot = id.slot();
            let lower = count_ink(slot, CELL / 2, CELL - CELL_PAD);
            assert!(
                lower >= 8,
                "{id:?} should paint cradle/stem in lower half (ink_px={lower})"
            );
        }
        // Mute X / range arcs live in the upper band (mic body sits lower).
        assert!(
            count_ink(IconId::MicMute.slot(), CELL_PAD, CELL / 2) >= 4,
            "MicMute should keep X ink in the upper half"
        );
        assert!(
            count_ink(IconId::MicNormal.slot(), CELL_PAD, CELL / 2) >= 4,
            "MicNormal should keep range-arc ink in the upper half"
        );
        assert!(
            count_ink(IconId::Speaker.slot(), CELL_PAD, CELL - CELL_PAD) >= 16,
            "Speaker cone+waves should bake ink"
        );
    }

    #[test]
    fn settings_gear_has_tooth_ink_near_rim() {
        // Regression: outline-at-28px lost diagonal teeth; filled cog must keep all 8.
        let atlas = raster_atlas_rgba();
        let slot = IconId::Settings.slot();
        let col = slot % GRID;
        let row = slot / GRID;
        let col0 = col * CELL;
        let row0 = row * CELL;
        let sample = |lx: u32, ly: u32| -> u8 {
            let i = ((row0 + ly) * ATLAS_SIZE + (col0 + lx)) * 4;
            atlas[i as usize]
        };
        // Keep in sync with `sd_settings_gear` R_TIP (build.rs); 3×3 at each tip.
        let mid = CELL / 2;
        let tip_r = ((CELL - 2 * CELL_PAD) as f32 * 0.41).round() as u32;
        let diag = ((tip_r as f32) * std::f32::consts::FRAC_1_SQRT_2).round() as u32;
        let tips = [
            (mid, mid.saturating_sub(tip_r)),
            (mid, mid + tip_r),
            (mid.saturating_sub(tip_r), mid),
            (mid + tip_r, mid),
            (mid.saturating_sub(diag), mid.saturating_sub(diag)),
            (mid + diag, mid.saturating_sub(diag)),
            (mid.saturating_sub(diag), mid + diag),
            (mid + diag, mid + diag),
        ];
        let tip_ink = |x: u32, y: u32| -> bool {
            for dy in 0..3u32 {
                for dx in 0..3u32 {
                    let px = x + dx - 1;
                    let py = y + dy - 1;
                    if px >= CELL_PAD
                        && py >= CELL_PAD
                        && px < CELL - CELL_PAD
                        && py < CELL - CELL_PAD
                        && sample(px, py) > 32
                    {
                        return true;
                    }
                }
            }
            false
        };
        let inked = tips.iter().filter(|(x, y)| tip_ink(*x, *y)).count();
        assert_eq!(
            inked, 8,
            "Settings gear should paint all 8 tooth tips (got {inked})"
        );
        assert!(
            sample(mid, mid) <= 32,
            "Settings gear hub hole must stay clear"
        );
    }

    #[test]
    fn direct_number_uv_matches_ascii_tight() {
        for code in 0..12u32 {
            let ch = direct_number_char(code);
            let from_ascii = uv_for_ascii(ch).expect("digit/sign ink");
            assert_eq!(direct_number_code_uv(code), from_ascii);
            // Tight UV must be narrower than a full CELL-2*PAD rect.
            let full_w = (CELL - 2 * CELL_PAD) as f32 / ATLAS_SIZE as f32;
            assert!(
                from_ascii[2] - from_ascii[0] < full_w + 1e-5,
                "code {code} UV width should be <= inner cell"
            );
        }
        let table = direct_number_uv_array_wgsl();
        assert!(table.contains(&format!("{:.8}", direct_number_code_uv(0)[0])));
        assert_eq!(table.matches("vec4(").count(), 12);
    }
}
