//! Procedural SDF icon baking for `ui-text` build script.

use image::{GrayImage, RgbImage};

use crate::atlas::blit_into_cell;
use crate::{CELL, CELL_PAD};

pub(crate) fn bake_icon(msdf_atlas: &mut [u8], raster_atlas: &mut [u8], slot: u32, icon: u32) {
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
