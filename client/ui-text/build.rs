//! Bake Tier-1 MSDF + raster atlases at **fixed em scale** (x00f9 bake/quad contract).
//!
//! Guarantees: each glyph is rendered at `PX_PER_EM` (not fit-to-cell). Metrics include
//! bearing + plane size so layout can place ink rects; pen uses advance + kern.
//! Runs on the host only — runtime `include_bytes!` the outputs.

use std::env;
use std::fs;
use std::path::PathBuf;

use fdsm::bezier::scanline::FillRule;
use fdsm::generate::generate_msdf;
use fdsm::render::{correct_sign_msdf, render_msdf};
use fdsm::shape::Shape;
use fdsm::transform::Transform;
use fdsm_ttf_parser::load_shape_from_face;
use image::{GrayImage, RgbImage};
use nalgebra::{Affine2, Similarity2, Vector2};
use ttf_parser::{Face, GlyphId};

const ATLAS_SIZE: u32 = 512;
const CELL: u32 = 32;
const CELL_PAD: u32 = 2;
const ASCII_BASE: u8 = 0x20;
const ASCII_COUNT: u32 = 95;
const ICON_COUNT: u32 = 21;
/// Fixed bake resolution: 1 em = this many texels (aspect preserved).
const PX_PER_EM: f64 = 20.0;
const RANGE: f64 = 3.0;
const METRICS_MAGIC: &[u8; 4] = b"ATM2";

fn main() {
    let manifest = PathBuf::from(env::var("CARGO_MANIFEST_DIR").unwrap());
    let out = PathBuf::from(env::var("OUT_DIR").unwrap());
    let font_path = manifest.join("fonts/SourceSans3-Regular.ttf");
    println!("cargo:rerun-if-changed={}", font_path.display());
    println!("cargo:rerun-if-changed=build.rs");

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

#[derive(Clone, Copy)]
struct GlyphBake {
    advance_em: f32,
    bearing_x_em: f32,
    /// Bottom of MSDF plane relative to baseline (em, y-up).
    bearing_y_em: f32,
    plane_w_em: f32,
    plane_h_em: f32,
    has_ink: bool,
    uv: [f32; 4],
}

fn bake_char(
    face: &Face<'_>,
    msdf_atlas: &mut [u8],
    raster_atlas: &mut [u8],
    slot: u32,
    c: u8,
    units_per_em: f32,
) -> GlyphBake {
    let advance = face
        .glyph_index(char::from(c))
        .and_then(|gid| face.glyph_hor_advance(gid))
        .map(|a| f32::from(a) / units_per_em)
        .unwrap_or(0.5);
    let empty = GlyphBake {
        advance_em: advance,
        bearing_x_em: 0.0,
        bearing_y_em: 0.0,
        plane_w_em: 0.0,
        plane_h_em: 0.0,
        has_ink: false,
        uv: uv_for_slot_full(slot),
    };
    let Some(gid) = face.glyph_index(char::from(c)) else {
        fill_empty_cell(msdf_atlas, slot);
        fill_empty_cell(raster_atlas, slot);
        return empty;
    };
    if c == b' ' {
        fill_empty_cell(msdf_atlas, slot);
        fill_empty_cell(raster_atlas, slot);
        return empty;
    }
    let Some(bbox) = face.glyph_bounding_box(gid) else {
        fill_empty_cell(msdf_atlas, slot);
        fill_empty_cell(raster_atlas, slot);
        return empty;
    };

    match generate_glyph_msdf(face, gid, bbox) {
        Some(gen) => {
            let uv = blit_into_cell(msdf_atlas, raster_atlas, slot, &gen.msdf, &gen.gray);
            GlyphBake {
                advance_em: advance,
                bearing_x_em: gen.bearing_x_em,
                bearing_y_em: gen.bearing_y_em,
                plane_w_em: gen.plane_w_em,
                plane_h_em: gen.plane_h_em,
                has_ink: true,
                uv,
            }
        }
        None => {
            fill_empty_cell(msdf_atlas, slot);
            fill_empty_cell(raster_atlas, slot);
            empty
        }
    }
}

struct GeneratedGlyph {
    msdf: RgbImage,
    gray: GrayImage,
    bearing_x_em: f32,
    bearing_y_em: f32,
    plane_w_em: f32,
    plane_h_em: f32,
}

fn generate_glyph_msdf(
    face: &Face<'_>,
    gid: GlyphId,
    bbox: ttf_parser::Rect,
) -> Option<GeneratedGlyph> {
    let mut shape = load_shape_from_face(face, gid)?;
    if shape.contours.is_empty() {
        return None;
    }

    let upe = f64::from(face.units_per_em());
    let x_min = f64::from(bbox.x_min);
    let y_min = f64::from(bbox.y_min);
    let y_max = f64::from(bbox.y_max);
    let gw = (f64::from(bbox.x_max) - x_min).max(1.0);
    let gh = (y_max - y_min).max(1.0);

    // Fixed em scale (not fit-to-cell).
    let shrinkage = upe / PX_PER_EM; // font units per texel
    let width = ((gw / shrinkage) + 2.0 * RANGE).ceil() as u32;
    let height = ((gh / shrinkage) + 2.0 * RANGE).ceil() as u32;
    // Soft clamp: if a glyph overflows the cell, shrink that glyph only.
    let max_inner = CELL - 2 * CELL_PAD;
    let scale = if width > max_inner || height > max_inner {
        let sx = max_inner as f64 / width as f64;
        let sy = max_inner as f64 / height as f64;
        sx.min(sy)
    } else {
        1.0
    };
    let width = ((width as f64) * scale)
        .round()
        .clamp(4.0, max_inner as f64) as u32;
    let height = ((height as f64) * scale)
        .round()
        .clamp(4.0, max_inner as f64) as u32;
    let shrink = shrinkage / scale;
    let range = RANGE * scale;
    // Soft-clamp shrinks texels; keep em metrics in true font space via effective px/em.
    let px_per_em = PX_PER_EM * scale;

    // Image Y-down; font Y-up → flip via negative Y scale after translate.
    let transformation = nalgebra::convert::<_, Affine2<f64>>(Similarity2::new(
        Vector2::new(range - x_min / shrink, range + y_max / shrink),
        0.0,
        1.0 / shrink,
    ));
    let flip = Affine2::from_matrix_unchecked(nalgebra::Matrix3::new(
        1.0, 0.0, 0.0, 0.0, -1.0, 0.0, 0.0, 0.0, 1.0,
    ));
    let transformation = transformation * flip;

    shape.transform(&transformation);
    let colored = Shape::edge_coloring_simple(shape, 0.03, u64::from(gid.0) * 7919 + 13);
    let prepared = colored.prepare();

    let mut msdf = RgbImage::new(width, height);
    generate_msdf(&prepared, range, &mut msdf);
    correct_sign_msdf(&mut msdf, &prepared, FillRule::Nonzero);

    let mut gray = GrayImage::new(width, height);
    render_msdf(&msdf, &mut gray, range);

    let plane_w_em = width as f32 / px_per_em as f32;
    let plane_h_em = height as f32 / px_per_em as f32;
    // Plane origin (bottom-left in font y-up) relative to pen/baseline, including MSDF range.
    let bearing_x_em = (x_min / upe) as f32 - (range / px_per_em) as f32;
    let bearing_y_em = (y_min / upe) as f32 - (range / px_per_em) as f32;

    Some(GeneratedGlyph {
        msdf,
        gray,
        bearing_x_em,
        bearing_y_em,
        plane_w_em,
        plane_h_em,
    })
}

/// Blit glyph bitmap into the cell (top-left + pad). Returns tight UV of the blit.
fn blit_into_cell(
    msdf_atlas: &mut [u8],
    raster_atlas: &mut [u8],
    slot: u32,
    msdf: &RgbImage,
    gray: &GrayImage,
) -> [f32; 4] {
    fill_empty_cell(msdf_atlas, slot);
    fill_empty_cell(raster_atlas, slot);
    let col0 = (slot % (ATLAS_SIZE / CELL)) * CELL;
    let row0 = (slot / (ATLAS_SIZE / CELL)) * CELL;
    let ox = CELL_PAD;
    let oy = CELL_PAD;
    let w = msdf.width().min(CELL - 2 * CELL_PAD);
    let h = msdf.height().min(CELL - 2 * CELL_PAD);
    for y in 0..h {
        for x in 0..w {
            let p = msdf.get_pixel(x, y).0;
            let g = gray.get_pixel(x, y).0[0];
            let ax = col0 + ox + x;
            let ay = row0 + oy + y;
            let i = ((ay * ATLAS_SIZE + ax) * 4) as usize;
            msdf_atlas[i] = p[0];
            msdf_atlas[i + 1] = p[1];
            msdf_atlas[i + 2] = p[2];
            msdf_atlas[i + 3] = 255;
            raster_atlas[i] = g;
            raster_atlas[i + 1] = g;
            raster_atlas[i + 2] = g;
            raster_atlas[i + 3] = 255;
        }
    }
    let s = ATLAS_SIZE as f32;
    let u0 = (col0 + ox) as f32 / s;
    let v0 = (row0 + oy) as f32 / s;
    let u1 = (col0 + ox + w) as f32 / s;
    let v1 = (row0 + oy + h) as f32 / s;
    [u0, v0, u1, v1]
}

fn uv_for_slot_full(slot: u32) -> [f32; 4] {
    let col = slot % (ATLAS_SIZE / CELL);
    let row = slot / (ATLAS_SIZE / CELL);
    let s = ATLAS_SIZE as f32;
    let cell = CELL as f32;
    let pad = CELL_PAD as f32;
    let u0 = (col as f32 * cell + pad) / s;
    let v0 = (row as f32 * cell + pad) / s;
    let u1 = (col as f32 * cell + cell - pad) / s;
    let v1 = (row as f32 * cell + cell - pad) / s;
    [u0, v0, u1, v1]
}

fn fill_empty_cell(atlas: &mut [u8], slot: u32) {
    let col0 = (slot % (ATLAS_SIZE / CELL)) * CELL;
    let row0 = (slot / (ATLAS_SIZE / CELL)) * CELL;
    for y in 0..CELL {
        for x in 0..CELL {
            let i = (((row0 + y) * ATLAS_SIZE + (col0 + x)) * 4) as usize;
            atlas[i] = 0;
            atlas[i + 1] = 0;
            atlas[i + 2] = 0;
            atlas[i + 3] = 255;
        }
    }
}

fn bake_icon(msdf_atlas: &mut [u8], raster_atlas: &mut [u8], slot: u32, icon: u32) {
    let inner = CELL - 2 * CELL_PAD;
    let mut msdf = RgbImage::from_pixel(inner, inner, image::Rgb([0, 0, 0]));
    let mut gray = GrayImage::from_pixel(inner, inner, image::Luma([0]));
    for y in 0..inner as i32 {
        for x in 0..inner as i32 {
            let lx = x as f32 / inner as f32;
            let ly = y as f32 / inner as f32;
            let d = icon_sdf(icon, lx, ly);
            let t = (d * 8.0).clamp(-1.0, 1.0);
            let v = ((t * 0.5 + 0.5) * 255.0).round().clamp(0.0, 255.0) as u8;
            msdf.put_pixel(x as u32, y as u32, image::Rgb([v, v, v]));
            let cov = if d >= 0.0 {
                ((d * 12.0).clamp(0.0, 1.0) * 255.0) as u8
            } else {
                0
            };
            gray.put_pixel(x as u32, y as u32, image::Luma([cov]));
        }
    }
    let _ = blit_into_cell(msdf_atlas, raster_atlas, slot, &msdf, &gray);
}

fn icon_sdf(icon: u32, x: f32, y: f32) -> f32 {
    match icon {
        0 => {
            let d1 = dist_to_segment(x, y, 0.2, 0.2, 0.8, 0.8) - 0.06;
            let d2 = dist_to_segment(x, y, 0.8, 0.2, 0.2, 0.8) - 0.06;
            -d1.min(d2)
        }
        1 => {
            let d1 = dist_to_segment(x, y, 0.2, 0.55, 0.42, 0.78) - 0.06;
            let d2 = dist_to_segment(x, y, 0.42, 0.78, 0.82, 0.28) - 0.06;
            -d1.min(d2)
        }
        2 => {
            let d1 = dist_to_segment(x, y, 0.35, 0.2, 0.65, 0.5) - 0.06;
            let d2 = dist_to_segment(x, y, 0.65, 0.5, 0.35, 0.8) - 0.06;
            -d1.min(d2)
        }
        3 => {
            let d1 = dist_to_segment(x, y, 0.2, 0.35, 0.5, 0.65) - 0.06;
            let d2 = dist_to_segment(x, y, 0.5, 0.65, 0.8, 0.35) - 0.06;
            -d1.min(d2)
        }
        // Link: two overlapping rings — thick stroke for ~22px UI (x0136).
        4 => {
            let r1 = sd_ring(x, y, 0.35, 0.50, 0.20, 0.09);
            let r2 = sd_ring(x, y, 0.65, 0.50, 0.20, 0.09);
            -r1.min(r2)
        }
        // Server: rack outline + 2 shelves — bold for small sizes (x0136).
        5 => {
            let frame = sd_box_outline(x, y, 0.50, 0.50, 0.30, 0.36, 0.085);
            let s1 = dist_to_segment(x, y, 0.28, 0.40, 0.72, 0.40) - 0.06;
            let s2 = dist_to_segment(x, y, 0.28, 0.60, 0.72, 0.60) - 0.06;
            -frame.min(s1).min(s2)
        }
        // Home: roof triangle + body (x0141).
        6 => {
            let roof1 = dist_to_segment(x, y, 0.18, 0.48, 0.50, 0.18) - 0.065;
            let roof2 = dist_to_segment(x, y, 0.50, 0.18, 0.82, 0.48) - 0.065;
            let body = sd_box_outline(x, y, 0.50, 0.62, 0.24, 0.22, 0.07);
            -roof1.min(roof2).min(body)
        }
        // Inventory: cube (front square + top/side edges · x0141).
        7 => {
            let face = sd_box_outline(x, y, 0.46, 0.56, 0.22, 0.22, 0.065);
            let top1 = dist_to_segment(x, y, 0.24, 0.34, 0.46, 0.22) - 0.055;
            let top2 = dist_to_segment(x, y, 0.46, 0.22, 0.68, 0.34) - 0.055;
            let side = dist_to_segment(x, y, 0.68, 0.34, 0.68, 0.78) - 0.055;
            -face.min(top1).min(top2).min(side)
        }
        // Public / Worlds: globe ring + meridians (x0141).
        8 => {
            let ring = sd_ring(x, y, 0.50, 0.50, 0.30, 0.07);
            let mer = sd_ring(x, y, 0.50, 0.50, 0.18, 0.055);
            let eq = dist_to_segment(x, y, 0.22, 0.50, 0.78, 0.50) - 0.055;
            let vert = dist_to_segment(x, y, 0.50, 0.20, 0.50, 0.80) - 0.055;
            -ring.min(mer).min(eq).min(vert)
        }
        // Settings: filled 8-tooth cog + hub hole (reads at ~28px).
        9 => sd_settings_gear(x, y),
        // Power / Exit: circle + vertical stem (x0141).
        10 => {
            let arc = sd_ring(x, y, 0.50, 0.56, 0.26, 0.075);
            let stem = dist_to_segment(x, y, 0.50, 0.16, 0.50, 0.50) - 0.065;
            -arc.min(stem)
        }
        // Wifi / Streaming: three arcs + dot (x0141).
        11 => {
            let a1 = sd_arc_top(x, y, 0.50, 0.72, 0.14, 0.055);
            let a2 = sd_arc_top(x, y, 0.50, 0.72, 0.26, 0.055);
            let a3 = sd_arc_top(x, y, 0.50, 0.72, 0.38, 0.055);
            let dot = (x - 0.50).hypot(y - 0.78) - 0.05;
            -a1.min(a2).min(a3).min(dot)
        }
        // Shop / My Shop: shopping bag (x0141).
        12 => {
            let body = sd_box_outline(x, y, 0.50, 0.58, 0.24, 0.24, 0.065);
            let h1 = dist_to_segment(x, y, 0.34, 0.34, 0.42, 0.22) - 0.055;
            let h2 = dist_to_segment(x, y, 0.42, 0.22, 0.58, 0.22) - 0.055;
            let h3 = dist_to_segment(x, y, 0.58, 0.22, 0.66, 0.34) - 0.055;
            -body.min(h1).min(h2).min(h3)
        }
        // Market: bag + face mark (x0141).
        13 => {
            let body = sd_box_outline(x, y, 0.50, 0.58, 0.24, 0.24, 0.065);
            let h1 = dist_to_segment(x, y, 0.34, 0.34, 0.42, 0.22) - 0.055;
            let h2 = dist_to_segment(x, y, 0.58, 0.22, 0.66, 0.34) - 0.055;
            let eye1 = (x - 0.42).hypot(y - 0.55) - 0.035;
            let eye2 = (x - 0.58).hypot(y - 0.55) - 0.035;
            let smile = dist_to_segment(x, y, 0.40, 0.66, 0.60, 0.66) - 0.045;
            -body.min(h1).min(h2).min(eye1).min(eye2).min(smile)
        }
        // MicMute: capsule + cradle + X (chrome voice).
        14 => sd_mic_mode(x, y, MicArcStyle::Mute),
        // MicWhisper: 1 arc.
        15 => sd_mic_mode(x, y, MicArcStyle::Whisper),
        // MicNormal: 2 arcs.
        16 => sd_mic_mode(x, y, MicArcStyle::Normal),
        // MicShout: 3 arcs.
        17 => sd_mic_mode(x, y, MicArcStyle::Shout),
        // MicBroadcast: 3 wider arcs with end ticks.
        18 => sd_mic_mode(x, y, MicArcStyle::Broadcast),
        // Speaker: cone + waves (Windows-style output).
        // Intentionally a hair thinner than mic SW (0.034): cone reads as outline at ~28px
        // without looking bold next to the level meter. Whole cone shifts left so the face
        // clears the first wave (pivot 0.52) without crowding the cell.
        19 => {
            const SW: f32 = 0.026;
            let cone1 = dist_to_segment(x, y, 0.18, 0.36, 0.38, 0.26) - SW;
            let cone2 = dist_to_segment(x, y, 0.18, 0.64, 0.38, 0.74) - SW;
            let cone3 = dist_to_segment(x, y, 0.18, 0.36, 0.18, 0.64) - SW;
            let face = dist_to_segment(x, y, 0.38, 0.26, 0.38, 0.74) - SW;
            let w1 = sd_arc_right(x, y, 0.52, 0.50, 0.14, SW);
            let w2 = sd_arc_right(x, y, 0.52, 0.50, 0.28, SW);
            -cone1.min(cone2).min(cone3).min(face).min(w1).min(w2)
        }
        // Shield: kite outline (Safe Mode).
        20 => {
            let top = dist_to_segment(x, y, 0.22, 0.28, 0.78, 0.28) - 0.055;
            let r = dist_to_segment(x, y, 0.78, 0.28, 0.62, 0.72) - 0.055;
            let tip = dist_to_segment(x, y, 0.62, 0.72, 0.50, 0.86) - 0.055;
            let tip2 = dist_to_segment(x, y, 0.50, 0.86, 0.38, 0.72) - 0.055;
            let l = dist_to_segment(x, y, 0.38, 0.72, 0.22, 0.28) - 0.055;
            -top.min(r).min(tip).min(tip2).min(l)
        }
        _ => -1.0, // outside; keep in sync with ICON_COUNT
    }
}

#[derive(Clone, Copy)]
enum MicArcStyle {
    Mute,
    Whisper,
    Normal,
    Shout,
    Broadcast,
}

/// Resonite-like mic capsule + range arcs (or mute X).
///
/// Stroke SDFs are negative near ink; we `min` them (union) then negate once so the
/// bake sees positive coverage. Combining already-negated fields with `min` would
/// intersect and clip the capsule to only the arc/X overlap (bottom half missing).
fn sd_mic_mode(x: f32, y: f32, style: MicArcStyle) -> f32 {
    // Hairline stroke; mic sits low so X / range arcs have clear air above the capsule.
    const SW: f32 = 0.034;
    // Capsule top ≈ 0.64-0.14-0.11 = 0.39; ornaments stay in y≲0.30.
    let body = sd_capsule_v(x, y, 0.50, 0.64, 0.11, 0.14, SW);
    let cradle_l = dist_to_segment(x, y, 0.34, 0.76, 0.34, 0.84) - SW;
    let cradle_b = dist_to_segment(x, y, 0.34, 0.84, 0.66, 0.84) - SW;
    let cradle_r = dist_to_segment(x, y, 0.66, 0.84, 0.66, 0.76) - SW;
    let stem = dist_to_segment(x, y, 0.50, 0.84, 0.50, 0.94) - SW;
    let mic = body.min(cradle_l).min(cradle_b).min(cradle_r).min(stem);

    // Arc pivots sit above the capsule; radii step ~0.10 so rings stay separable.
    const ARC_CY: f32 = 0.28;
    let stroke = match style {
        MicArcStyle::Mute => {
            let x1 = dist_to_segment(x, y, 0.28, 0.06, 0.72, 0.28) - SW;
            let x2 = dist_to_segment(x, y, 0.72, 0.06, 0.28, 0.28) - SW;
            mic.min(x1).min(x2)
        }
        MicArcStyle::Whisper => {
            let a1 = sd_arc_top(x, y, 0.50, ARC_CY, 0.14, SW);
            mic.min(a1)
        }
        MicArcStyle::Normal => {
            let a1 = sd_arc_top(x, y, 0.50, ARC_CY, 0.12, SW);
            let a2 = sd_arc_top(x, y, 0.50, ARC_CY, 0.22, SW);
            mic.min(a1).min(a2)
        }
        MicArcStyle::Shout => {
            let a1 = sd_arc_top(x, y, 0.50, ARC_CY, 0.10, SW);
            let a2 = sd_arc_top(x, y, 0.50, ARC_CY, 0.20, SW);
            let a3 = sd_arc_top(x, y, 0.50, ARC_CY, 0.30, SW);
            mic.min(a1).min(a2).min(a3)
        }
        MicArcStyle::Broadcast => {
            let a1 = sd_arc_top(x, y, 0.50, ARC_CY, 0.12, SW);
            let a2 = sd_arc_top(x, y, 0.50, ARC_CY, 0.22, SW);
            let a3 = sd_arc_top(x, y, 0.50, ARC_CY, 0.32, SW);
            let t1 = dist_to_segment(x, y, 0.18, 0.10, 0.18, 0.20) - SW;
            let t2 = dist_to_segment(x, y, 0.82, 0.10, 0.82, 0.20) - SW;
            mic.min(a1).min(a2).min(a3).min(t1).min(t2)
        }
    };
    -stroke
}

/// Vertical capsule outline centered at (cx, cy); `half_h` along y, `r` radius.
fn sd_capsule_v(x: f32, y: f32, cx: f32, cy: f32, r: f32, half_h: f32, half_w: f32) -> f32 {
    let y0 = (y - cy).clamp(-half_h, half_h);
    ((x - cx).hypot(y - cy - y0) - r).abs() - half_w
}

/// Right-opening arc (speaker waves); uses the right half of a ring (x ≥ cx).
fn sd_arc_right(x: f32, y: f32, cx: f32, cy: f32, r: f32, half_w: f32) -> f32 {
    let ring = sd_ring(x, y, cx, cy, r, half_w);
    if x < cx {
        ring + (cx - x)
    } else {
        ring
    }
}

/// Settings cog: filled 8-tooth gear with center hole.
///
/// At ~28px an outline cog loses diagonal teeth (cardinals float as dots). A filled
/// silhouette keeps all 8 teeth attached to the rim; hub stays open.
fn sd_settings_gear(x: f32, y: f32) -> f32 {
    const CX: f32 = 0.50;
    const CY: f32 = 0.50;
    const N: f32 = 8.0;
    const R_HOLE: f32 = 0.11;
    const R_ROOT: f32 = 0.27;
    const R_TIP: f32 = 0.41;
    // Tooth width as a fraction of half-sector (0..=1).
    const TOOTH_FRAC: f32 = 0.50;
    // Angular blend width (fraction of sector) for continuous flanks.
    const FLANK_FRAC: f32 = 0.10;

    let dx = x - CX;
    let dy = y - CY;
    let r = dx.hypot(dy);
    let ang = dy.atan2(dx);
    let sector = std::f32::consts::TAU / N;
    // Center a tooth on each multiple of `sector` (cardinals + diagonals).
    let local = (ang + sector * 0.5).rem_euclid(sector) - sector * 0.5;
    let tooth_half = sector * 0.5 * TOOTH_FRAC;
    let flank = sector * FLANK_FRAC;
    let t = ((tooth_half - local.abs()) / flank).clamp(0.0, 1.0);
    let s = t * t * (3.0 - 2.0 * t);
    let r_out = R_ROOT + (R_TIP - R_ROOT) * s;
    let solid = (r - r_out).max(R_HOLE - r);
    -solid
}

/// Signed distance to a ring (circle annulus). Negative near the stroke.
fn sd_ring(x: f32, y: f32, cx: f32, cy: f32, r: f32, half_w: f32) -> f32 {
    ((x - cx).hypot(y - cy) - r).abs() - half_w
}

/// Upper half of a ring (y ≤ cy), for wifi-style arcs.
fn sd_arc_top(x: f32, y: f32, cx: f32, cy: f32, r: f32, half_w: f32) -> f32 {
    let ring = sd_ring(x, y, cx, cy, r, half_w);
    if y > cy + half_w {
        1.0
    } else {
        ring
    }
}

/// Axis-aligned box outline (outer half-extents `hx`/`hy`, stroke `half_w`).
fn sd_box_outline(x: f32, y: f32, cx: f32, cy: f32, hx: f32, hy: f32, half_w: f32) -> f32 {
    let dx = (x - cx).abs() - hx;
    let dy = (y - cy).abs() - hy;
    let outside = dx.max(0.0).hypot(dy.max(0.0)) + dx.max(dy).min(0.0);
    outside.abs() - half_w
}

fn dist_to_segment(px: f32, py: f32, ax: f32, ay: f32, bx: f32, by: f32) -> f32 {
    let abx = bx - ax;
    let aby = by - ay;
    let apx = px - ax;
    let apy = py - ay;
    let ab2 = abx * abx + aby * aby;
    let t = if ab2 < 1e-8 {
        0.0
    } else {
        ((apx * abx + apy * aby) / ab2).clamp(0.0, 1.0)
    };
    let qx = ax + abx * t;
    let qy = ay + aby * t;
    (px - qx).hypot(py - qy)
}

fn write_metrics(path: &PathBuf, baseline_from_line_bottom_em: f32, metrics: &[GlyphBake]) {
    // ATM2 header: magic[4] + baseline_em f32 + count u32 + pad u32
    // per glyph 32 bytes: advance, bx, by, pw, ph, u0, v0, u1, v1 packed as 8×f32 + has_ink in last as bits...
    // Simpler: 8×f32 + u32 ink + 3×u32 pad = 48 bytes — keep 36: 7×f32 + u32 = 32 bytes
    // advance, bx, by, pw, ph, u0,v0,u1 (v1 and ink): use 9 f32 would be odd.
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

fn write_kern(path: &PathBuf, pairs: &[(u16, f32)]) {
    let mut buf = Vec::with_capacity(4 + pairs.len() * 8);
    buf.extend_from_slice(&(pairs.len() as u32).to_le_bytes());
    for &(key, v) in pairs {
        buf.extend_from_slice(&key.to_le_bytes());
        buf.extend_from_slice(&0u16.to_le_bytes());
        buf.extend_from_slice(&v.to_le_bytes());
    }
    fs::write(path, buf).expect("write kern");
}
