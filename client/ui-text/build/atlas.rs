//! Glyph MSDF + raster cell baking and atlas blitting for `ui-text` build script.

use fdsm::bezier::scanline::FillRule;
use fdsm::generate::generate_msdf;
use fdsm::render::{correct_sign_msdf, render_msdf};
use fdsm::shape::Shape;
use fdsm::transform::Transform;
use fdsm_ttf_parser::load_shape_from_face;
use image::{GrayImage, RgbImage};
use nalgebra::{Affine2, Similarity2, Vector2};
use ttf_parser::{Face, GlyphId};

use crate::{ATLAS_SIZE, CELL, CELL_PAD, PX_PER_EM, RANGE};

#[derive(Clone, Copy)]
pub(crate) struct GlyphBake {
    pub(crate) advance_em: f32,
    pub(crate) bearing_x_em: f32,
    /// Bottom of MSDF plane relative to baseline (em, y-up).
    pub(crate) bearing_y_em: f32,
    pub(crate) plane_w_em: f32,
    pub(crate) plane_h_em: f32,
    pub(crate) has_ink: bool,
    pub(crate) uv: [f32; 4],
}

pub(crate) fn bake_char(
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
pub(crate) fn blit_into_cell(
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

pub(crate) fn uv_for_slot_full(slot: u32) -> [f32; 4] {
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
