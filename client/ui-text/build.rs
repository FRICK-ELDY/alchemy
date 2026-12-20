//! Bake Tier-1 MSDF + raster atlases at **fixed em scale** (x00f9 bake/quad contract).
//!
//! Guarantees: each glyph is rendered at `PX_PER_EM` (not fit-to-cell). Metrics include
//! bearing + plane size so layout can place ink rects; pen uses advance + kern.
//! Runs on the host only — runtime `include_bytes!` the outputs.

#[path = "build/atlas.rs"]
mod atlas;
#[path = "build/icon_sdf.rs"]
mod icon_sdf;

use std::env;
use std::fs;
use std::path::{Path, PathBuf};

use ttf_parser::Face;

use atlas::{bake_char, uv_for_slot_full, GlyphBake};
use icon_sdf::bake_icon;

pub(crate) const ATLAS_SIZE: u32 = 512;
pub(crate) const CELL: u32 = 32;
pub(crate) const CELL_PAD: u32 = 2;
const ASCII_BASE: u8 = 0x20;
const ASCII_COUNT: u32 = 95;
const ICON_COUNT: u32 = 21;
/// Fixed bake resolution: 1 em = this many texels (aspect preserved).
pub(crate) const PX_PER_EM: f64 = 20.0;
pub(crate) const RANGE: f64 = 3.0;
const METRICS_MAGIC: &[u8; 4] = b"ATM2";

fn main() {
    let manifest = PathBuf::from(env::var("CARGO_MANIFEST_DIR").unwrap());
    let out = PathBuf::from(env::var("OUT_DIR").unwrap());
    let font_path = manifest.join("fonts/SourceSans3-Regular.ttf");
    println!("cargo:rerun-if-changed={}", font_path.display());
    println!("cargo:rerun-if-changed=build.rs");
    println!("cargo:rerun-if-changed=build/atlas.rs");
    println!("cargo:rerun-if-changed=build/icon_sdf.rs");

    let font_data = fs::read(&font_path).expect("read SourceSans3-Regular.ttf");
    let face = Face::parse(&font_data, 0).expect("parse Source Sans 3");
    let units_per_em = f32::from(face.units_per_em());
    // typically negative. Line-box bottom -> baseline (board y-up):
    // baseline = origin_y + (-descender_em) * size.
    let descender_em = f32::from(face.descender()) / units_per_em;
    let baseline_from_line_bottom_em = -descender_em;

    let mut msdf = vec![0u8; (ATLAS_SIZE * ATLAS_SIZE * 4) as usize];
    let mut raster = vec![0u8; (ATLAS_SIZE * ATLAS_SIZE * 4) as usize];
    let mut metrics = Vec::with_capacity((ASCII_COUNT + ICON_COUNT) as usize);
    let mut kern_pairs: Vec<(u16, f32)> = Vec::new();

    for c in ASCII_BASE..=0x7E {
        let slot = u32::from(c - ASCII_BASE);
        metrics.push(bake_char(
            &face,
            &mut msdf,
            &mut raster,
            slot,
            c,
            units_per_em,
        ));
    }

    for icon in 0..ICON_COUNT {
        let slot = ASCII_COUNT + icon;
        bake_icon(&mut msdf, &mut raster, slot, icon);
        // Icons: 1em square plane, bearing 0 / baseline-aligned bottom.
        metrics.push(GlyphBake {
            advance_em: 1.0,
            bearing_x_em: 0.0,
            bearing_y_em: 0.0,
            plane_w_em: 1.0,
            plane_h_em: 1.0,
            has_ink: true,
            uv: uv_for_slot_full(slot),
        });
    }

    if let Some(kern) = face.tables().kern {
        for c0 in ASCII_BASE..=0x7E {
            let Some(g0) = face.glyph_index(char::from(c0)) else {
                continue;
            };
            for c1 in ASCII_BASE..=0x7E {
                let Some(g1) = face.glyph_index(char::from(c1)) else {
                    continue;
                };
                let mut value = 0i16;
                for st in kern.subtables {
                    if !st.horizontal {
                        continue;
                    }
                    if let Some(v) = st.glyphs_kerning(g0, g1) {
                        value = v;
                        break;
                    }
                }
                if value != 0 {
                    let key = (u16::from(c0) << 8) | u16::from(c1);
                    kern_pairs.push((key, f32::from(value) / units_per_em));
                }
            }
        }
    }
    kern_pairs.sort_by_key(|e| e.0);
    kern_pairs.dedup_by_key(|e| e.0);

    write_metrics(
        &out.join("glyph_metrics.bin"),
        baseline_from_line_bottom_em,
        &metrics,
    );
    write_kern(&out.join("kern_pairs.bin"), &kern_pairs);
    fs::write(out.join("msdf_atlas.bin"), &msdf).expect("write msdf");
    fs::write(out.join("raster_atlas.bin"), &raster).expect("write raster");
}

fn write_metrics(path: &Path, baseline_from_line_bottom_em: f32, metrics: &[GlyphBake]) {
    // ATM2 header: magic[4] + baseline_em f32 + count u32 + pad u32
    // Layout: [adv][bx][by][pw][ph][u0][v0][u1][v1][ink_u32] = 40 bytes
    let mut buf = Vec::with_capacity(16 + metrics.len() * 40);
    buf.extend_from_slice(METRICS_MAGIC);
    buf.extend_from_slice(&baseline_from_line_bottom_em.to_le_bytes());
    buf.extend_from_slice(&(metrics.len() as u32).to_le_bytes());
    buf.extend_from_slice(&0u32.to_le_bytes());
    for g in metrics {
        buf.extend_from_slice(&g.advance_em.to_le_bytes());
        buf.extend_from_slice(&g.bearing_x_em.to_le_bytes());
        buf.extend_from_slice(&g.bearing_y_em.to_le_bytes());
        buf.extend_from_slice(&g.plane_w_em.to_le_bytes());
        buf.extend_from_slice(&g.plane_h_em.to_le_bytes());
        buf.extend_from_slice(&g.uv[0].to_le_bytes());
        buf.extend_from_slice(&g.uv[1].to_le_bytes());
        buf.extend_from_slice(&g.uv[2].to_le_bytes());
        buf.extend_from_slice(&g.uv[3].to_le_bytes());
        buf.extend_from_slice(&(u32::from(g.has_ink)).to_le_bytes());
    }
    fs::write(path, buf).expect("write metrics");
}

fn write_kern(path: &Path, pairs: &[(u16, f32)]) {
    let mut buf = Vec::with_capacity(4 + pairs.len() * 8);
    buf.extend_from_slice(&(pairs.len() as u32).to_le_bytes());
    for &(key, v) in pairs {
        buf.extend_from_slice(&key.to_le_bytes());
        buf.extend_from_slice(&0u16.to_le_bytes());
        buf.extend_from_slice(&v.to_le_bytes());
    }
    fs::write(path, buf).expect("write kern");
}
