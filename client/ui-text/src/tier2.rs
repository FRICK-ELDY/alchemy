//! Tier 2 on-demand CJK / mixed-script atlas (x00fe / T2).
//!
//! Guarantees: client-bundled OFL Noto Sans JP only (Latin covered by the same face);
//! cosmic-text shaping (no fontconfig); etagere shelf pack; 2048² R8 LRU;
//! **frame pin** — glyphs emitted after [`Self::begin_frame`] are never evicted until the
//! **next** [`Self::begin_frame`] on **this** atlas. Call `begin_frame` once per render
//! frame per atlas that will pack (Dash vs boards are separate instances — issue #316).
//! Non-guarantees: Bidi; world-distributed TTF; wasm builds (feature-gated off);
//! shape-result cache across identical labels (buffer is reused, text still reshaped).
//! Under atlas pressure, ink glyphs may fail allocate; callers should treat
//! [`Tier2Layout::omitted_glyphs`] as a whole-label failure (placeholder).
//! Zero-ink glyphs (spaces) are [`EnsureGlyph::NoInk`] and must not set omit.

#![cfg(feature = "tier2")]

use std::collections::HashMap;

use cosmic_text::{
    fontdb, Attrs, Buffer, CacheKey, Family, FontSystem, Metrics, Shaping, SwashCache,
    SwashContent, SwashImage,
};
use etagere::{size2, AllocId, Allocation, AtlasAllocator};

use crate::atlas::FLAG_RASTER;

/// Tier2 atlas edge (Lens §5 危険①).
pub const TIER2_ATLAS_SIZE: u32 = 2048;
/// `GpuUiPrim` flags bit1 — sample a Tier2 atlas (boards or dash).
pub const FLAG_TIER2: u8 = 0x02;
/// `GpuUiPrim` flags bit2 — with [`FLAG_TIER2`], sample the **Dash** Tier2 atlas
/// (`tier2_dash_atlas`); clear ⇒ boards atlas (`tier2_atlas`).
pub const FLAG_TIER2_DASH: u8 = 0x04;
/// Combined flags for Tier2 grayscale glyphs on the **boards** atlas (KB / Context).
/// [`Tier2Atlas::layout_glyphs`] always emits this; Dash packs then OR [`FLAG_TIER2_DASH`].
pub const FLAG_TIER2_RASTER: u8 = FLAG_RASTER | FLAG_TIER2;
/// Convenience = [`FLAG_TIER2_RASTER`] \| [`FLAG_TIER2_DASH`] for callers building flags
/// from scratch. Hot path keeps atlas emission as [`FLAG_TIER2_RASTER`] and ORs the dash bit.
pub const FLAG_TIER2_DASH_RASTER: u8 = FLAG_TIER2_RASTER | FLAG_TIER2_DASH;

/// Match Tier1 `CELL_PAD` spirit; linear sampler bleed guard.
const PAD: i32 = 2;

/// One placed glyph quad in board space (y-up), UVs into the Tier2 atlas.
#[derive(Clone, Copy, Debug)]
pub struct Tier2GlyphQuad {
    pub rect: [f32; 4],
    pub uv: [f32; 4],
    pub flags: u8,
}

/// Result of [`Tier2Atlas::layout_glyphs`].
#[derive(Clone, Debug, Default)]
pub struct Tier2Layout {
    pub quads: Vec<Tier2GlyphQuad>,
    /// At least one shaped glyph could not be atlas-allocated (all slots pinned / full).
    /// Callers should fall back to a whole-label placeholder rather than partial text.
    pub omitted_glyphs: bool,
}

/// CPU-side dirty rectangle to upload (texel xywh, R8 bytes).
#[derive(Clone, Debug)]
pub struct Tier2DirtyRect {
    pub x: u32,
    pub y: u32,
    pub w: u32,
    pub h: u32,
    pub bytes: Vec<u8>,
}

struct Slot {
    alloc_id: AllocId,
    uv: [f32; 4],
    /// LRU generation among **unpinned** candidates (higher = more recent).
    gen: u64,
    /// Frame id that last used this slot; equals [`Tier2Atlas::frame`] ⇒ pinned.
    pin_frame: u64,
    place_w: u32,
    place_h: u32,
    left: i32,
    top: i32,
}

/// Outcome of atlas ensure — no-ink must not be confused with allocate failure.
enum EnsureGlyph {
    /// Covered glyph with atlas UV.
    Quad {
        uv: [f32; 4],
        place_w: u32,
        place_h: u32,
        left: i32,
        top: i32,
    },
    /// Space / zero-coverage mark: skip quad; advance already in shaped positions.
    NoInk,
    /// Atlas allocate / blit failed under pin pressure (or missing image).
    Failed,
}

/// On-demand raster atlas + shaper for non-ASCII / mixed labels.
pub struct Tier2Atlas {
    font_system: FontSystem,
    swash: SwashCache,
    buffer: Buffer,
    allocator: AtlasAllocator,
    slots: HashMap<CacheKey, Slot>,
    /// Slots with `pin_frame != frame` (eligible for LRU). Maintained for O(1) empty check.
    unpinned_count: usize,
    pixels: Vec<u8>,
    gen: u64,
    /// Incremented by [`Self::begin_frame`]. Current frame pins slots to this id.
    frame: u64,
    dirty: Vec<Tier2DirtyRect>,
    /// Scratch for pad-clear + GPU upload staging (reused across blits).
    scratch: Vec<u8>,
}

impl Tier2Atlas {
    /// Allocate a full atlas (FontSystem + 2048² R8). Dash and boards each own one
    /// instance today (issue #316 pin isolation); sharing FontSystem / pixel buffers
    /// across instances is a future memory optimization (esp. XR).
    pub fn new() -> Self {
        let mut db = fontdb::Database::new();
        // Noto Sans JP includes Latin; avoid re-embedding Source Sans (T1 bake already has it).
        db.load_font_data(include_bytes!("../fonts/NotoSansJP-Regular.ttf").to_vec());
        db.set_sans_serif_family("Noto Sans JP");
        let mut font_system = FontSystem::new_with_locale_and_db("ja-JP".into(), db);
        let metrics = Metrics::new(16.0, 20.0);
        let buffer = Buffer::new(&mut font_system, metrics);
        let size = TIER2_ATLAS_SIZE as i32;
        Self {
            font_system,
            swash: SwashCache::new(),
            buffer,
            allocator: AtlasAllocator::new(size2(size, size)),
            slots: HashMap::new(),
            unpinned_count: 0,
            pixels: vec![0u8; (TIER2_ATLAS_SIZE * TIER2_ATLAS_SIZE) as usize],
            gen: 1,
            frame: 1,
            dirty: Vec::new(),
            scratch: Vec::new(),
        }
    }

    /// Start a new **render-frame** pin epoch. Previously pinned slots become LRU-eligible.
    ///
    /// Call **once per frame** from the surface before any `pack_*` that may emit Tier2
    /// glyphs. Do **not** call inside each `pack_paint_to_gpu` — a second pack in the same
    /// frame must keep the first pack's pins.
    pub fn begin_frame(&mut self) {
        self.frame = self.frame.wrapping_add(1);
        if self.frame == 0 {
            self.frame = 1;
            for slot in self.slots.values_mut() {
                slot.pin_frame = 0;
            }
        }
        self.unpinned_count = self.slots.len();
    }

    /// Drain dirty uploads since last call (for `queue.write_texture`).
    pub fn take_dirty(&mut self) -> Vec<Tier2DirtyRect> {
        std::mem::take(&mut self.dirty)
    }

    /// Layout `text` at `size_px` with origin at the line box bottom-left (board y-up).
    ///
    /// Baseline contract matches Tier1 ASCII pack: caller passes
    /// `origin_y = panel_h - canvas_top - size_px` (line box bottom). Cosmic places ink
    /// relative to the run baseline; we map that baseline to
    /// `origin_y + baseline_from_line_bottom_em() * size` (same as Tier1).
    ///
    /// If [`Tier2Layout::omitted_glyphs`] is set, prefer a whole-label placeholder — partial
    /// glyph drops under pin pressure are not a supported presentation mode.
    pub fn layout_glyphs(
        &mut self,
        text: &str,
        origin_x: f32,
        origin_y: f32,
        size_px: f32,
    ) -> Tier2Layout {
        let size = size_px.max(8.0);
        let metrics = Metrics::new(size, size * 1.25);
        self.buffer.set_metrics(&mut self.font_system, metrics);
        let attrs = Attrs::new().family(Family::SansSerif);
        self.buffer
            .set_size(&mut self.font_system, Some(8192.0), Some(size * 2.0));
        self.buffer
            .set_text(&mut self.font_system, text, &attrs, Shaping::Advanced);
        self.buffer.shape_until_scroll(&mut self.font_system, false);

        // Snapshot physical glyphs first — `layout_runs` borrows `buffer`, while
        // `ensure_glyph` needs `&mut self` (atlas / swash).
        // Y: cosmic `Buffer::draw` + `SwashCache::with_pixels` put image origin at
        // `(physical.x + left, line_y + physical.y - top)` in y-down; relative to the
        // baseline (`line_y`) that is `(left, physical.y - top)`. Board y-up anchors the
        // same baseline as Tier1 so a tight label clip does not slice glyphs into slivers.
        let board_baseline = origin_y + crate::baseline_from_line_bottom_em() * size;
        let mut planned: Vec<cosmic_text::PhysicalGlyph> = Vec::new();
        for run in self.buffer.layout_runs() {
            for glyph in run.glyphs.iter() {
                planned.push(glyph.physical((0.0, 0.0), 1.0));
            }
        }

        let mut out = Vec::with_capacity(planned.len());
        let mut omitted_glyphs = false;
        for physical in planned {
            match self.ensure_glyph(physical.cache_key) {
                EnsureGlyph::NoInk => {
                    // Space / mark with no coverage: advance already in physical.x of neighbors.
                }
                EnsureGlyph::Failed => {
                    omitted_glyphs = true;
                }
                EnsureGlyph::Quad {
                    uv,
                    place_w,
                    place_h,
                    left,
                    top,
                } => {
                    let img_x = origin_x + physical.x as f32 + left as f32;
                    let board_top = board_baseline - physical.y as f32 + top as f32;
                    let board_bottom = board_top - place_h as f32;
                    out.push(Tier2GlyphQuad {
                        rect: [img_x, board_bottom, place_w as f32, place_h as f32],
                        uv,
                        flags: FLAG_TIER2_RASTER,
                    });
                }
            }
        }
        Tier2Layout {
            quads: out,
            omitted_glyphs,
        }
    }

    fn ensure_glyph(&mut self, key: CacheKey) -> EnsureGlyph {
        if let Some(slot) = self.slots.get_mut(&key) {
            if slot.pin_frame != self.frame {
                self.unpinned_count = self.unpinned_count.saturating_sub(1);
            }
            slot.gen = self.gen;
            slot.pin_frame = self.frame;
            self.gen = self.gen.wrapping_add(1);
            // Defensive: NoInk never inserts a slot (w/h≤0 returns before allocate).
            // Kept so a future cache of zero-ink keys would stay consistent.
            if slot.place_w == 0 || slot.place_h == 0 {
                return EnsureGlyph::NoInk;
            }
            return EnsureGlyph::Quad {
                uv: slot.uv,
                place_w: slot.place_w,
                place_h: slot.place_h,
                left: slot.left,
                top: slot.top,
            };
        }

        let Some(image) = self.swash.get_image(&mut self.font_system, key).clone() else {
            return EnsureGlyph::Failed;
        };
        let w = image.placement.width as i32;
        let h = image.placement.height as i32;
        if w <= 0 || h <= 0 {
            // Whitespace / zero-ink: not an atlas failure.
            return EnsureGlyph::NoInk;
        }
        let alloc_w = w + PAD * 2;
        let alloc_h = h + PAD * 2;

        let allocation = loop {
            if let Some(a) = self.allocator.allocate(size2(alloc_w, alloc_h)) {
                break a;
            }
            // Never steal texels that already backed quads emitted this frame.
            if !self.evict_one_unpinned() {
                return EnsureGlyph::Failed;
            }
        };

        let Some(uv) = self.blit_glyph(&allocation, &image) else {
            self.allocator.deallocate(allocation.id);
            return EnsureGlyph::Failed;
        };
        self.slots.insert(
            key,
            Slot {
                alloc_id: allocation.id,
                uv,
                gen: self.gen,
                pin_frame: self.frame,
                place_w: image.placement.width,
                place_h: image.placement.height,
                left: image.placement.left,
                top: image.placement.top,
            },
        );
        self.gen = self.gen.wrapping_add(1);
        EnsureGlyph::Quad {
            uv,
            place_w: image.placement.width,
            place_h: image.placement.height,
            left: image.placement.left,
            top: image.placement.top,
        }
    }

    fn blit_glyph(&mut self, allocation: &Allocation, image: &SwashImage) -> Option<[f32; 4]> {
        let w = image.placement.width;
        let h = image.placement.height;
        let rect = allocation.rectangle;
        let pad = PAD as u32;
        let alloc_x = rect.min.x as u32;
        let alloc_y = rect.min.y as u32;
        let alloc_w = (rect.width() as u32).max(1);
        let alloc_h = (rect.height() as u32).max(1);
        let dst_x = alloc_x + pad;
        let dst_y = alloc_y + pad;
        let atlas_w = TIER2_ATLAS_SIZE;
        let alloc_bytes = (alloc_w * alloc_h) as usize;

        // Zero the whole allocation (including PAD) so linear filter does not bleed old ink.
        for row in 0..alloc_h {
            let dst_off = ((alloc_y + row) * atlas_w + alloc_x) as usize;
            self.pixels[dst_off..dst_off + alloc_w as usize].fill(0);
        }

        match image.content {
            SwashContent::Mask | SwashContent::SubpixelMask => {
                if image.data.len() < (w * h) as usize {
                    return None;
                }
                for row in 0..h {
                    let src_off = (row * w) as usize;
                    let dst_off = ((dst_y + row) * atlas_w + dst_x) as usize;
                    self.pixels[dst_off..dst_off + w as usize]
                        .copy_from_slice(&image.data[src_off..src_off + w as usize]);
                }
            }
            SwashContent::Color => {
                if image.data.len() < (w * h * 4) as usize {
                    return None;
                }
                for row in 0..h {
                    for col in 0..w {
                        let i = (row * w + col) as usize;
                        let dst_off = ((dst_y + row) * atlas_w + dst_x + col) as usize;
                        self.pixels[dst_off] = image.data[i * 4 + 3];
                    }
                }
            }
        }

        // Stage cleared allocation (PAD + ink) for GPU upload.
        // Trade-off: clone into dirty so `scratch` keeps capacity across glyphs; each
        // new dirty rect still allocates once (acceptable vs dual-buffer ownership).
        self.scratch.clear();
        if self.scratch.capacity() < alloc_bytes {
            self.scratch.reserve(alloc_bytes);
        }
        self.scratch.resize(alloc_bytes, 0);
        for row in 0..alloc_h {
            let src_off = ((alloc_y + row) * atlas_w + alloc_x) as usize;
            let dst_off = (row * alloc_w) as usize;
            self.scratch[dst_off..dst_off + alloc_w as usize]
                .copy_from_slice(&self.pixels[src_off..src_off + alloc_w as usize]);
        }
        self.dirty.push(Tier2DirtyRect {
            x: alloc_x,
            y: alloc_y,
            w: alloc_w,
            h: alloc_h,
            bytes: self.scratch.clone(),
        });
        let s = TIER2_ATLAS_SIZE as f32;
        Some([
            dst_x as f32 / s,
            dst_y as f32 / s,
            (dst_x + w) as f32 / s,
            (dst_y + h) as f32 / s,
        ])
    }

    /// Evict the least-recently-used slot that is **not** pinned to the current frame.
    /// `unpinned_count == 0` → O(1) refuse. Otherwise O(n) min scan — fine for Dash-scale
    /// overflow; replace with a heap only if profiling shows pressure.
    fn evict_one_unpinned(&mut self) -> bool {
        if self.unpinned_count == 0 {
            return false;
        }
        let frame = self.frame;
        let Some((&key, _)) = self
            .slots
            .iter()
            .filter(|(_, s)| s.pin_frame != frame)
            .min_by_key(|(_, s)| s.gen)
        else {
            self.unpinned_count = 0;
            return false;
        };
        if let Some(slot) = self.slots.remove(&key) {
            self.allocator.deallocate(slot.alloc_id);
            self.unpinned_count = self.unpinned_count.saturating_sub(1);
            true
        } else {
            false
        }
    }
}

impl Default for Tier2Atlas {
    fn default() -> Self {
        Self::new()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn region_checksum(atlas: &Tier2Atlas, uv: [f32; 4]) -> u64 {
        let s = TIER2_ATLAS_SIZE as f32;
        let x0 = (uv[0] * s).floor() as u32;
        let y0 = (uv[1] * s).floor() as u32;
        let x1 = (uv[2] * s).ceil() as u32;
        let y1 = (uv[3] * s).ceil() as u32;
        let mut h = 0xcbf29ce484222325u64;
        for y in y0..y1.min(TIER2_ATLAS_SIZE) {
            for x in x0..x1.min(TIER2_ATLAS_SIZE) {
                let b = atlas.pixels[(y * TIER2_ATLAS_SIZE + x) as usize];
                h ^= u64::from(b);
                h = h.wrapping_mul(0x100000001b3);
            }
        }
        h
    }

    #[test]
    fn space_is_no_ink_not_omitted() {
        let mut atlas = Tier2Atlas::new();
        atlas.begin_frame();
        let layout = atlas.layout_glyphs("日本語 テスト", 0.0, 0.0, 24.0);
        assert!(
            !layout.omitted_glyphs,
            "whitespace must not force whole-label omit"
        );
        // Quads for ink glyphs only; space advances via shaped positions.
        assert!(
            layout.quads.len() >= 5,
            "expected CJK ink quads around space, got {}",
            layout.quads.len()
        );
        for q in &layout.quads {
            assert!(
                q.rect[3] > 8.0,
                "glyph height too flat (placement bug): {:?}",
                q.rect
            );
        }
    }

    #[test]
    fn latin_via_tier2_has_readable_quad_heights() {
        // Em-dash / non-ASCII punctuation forces Tier2 for whole English labels.
        let mut atlas = Tier2Atlas::new();
        atlas.begin_frame();
        let layout = atlas.layout_glyphs("Signed in - join a public session", 0.0, 0.0, 12.0);
        assert!(!layout.omitted_glyphs);
        assert!(layout.quads.len() > 10);
        let tall = layout.quads.iter().filter(|q| q.rect[3] >= 6.0).count();
        assert!(
            tall >= 10,
            "expected letter-sized quads, tall={tall} / {}",
            layout.quads.len()
        );
        for q in &layout.quads {
            assert!(q.rect[2] > 0.0 && q.rect[3] > 0.0);
        }
    }

    #[test]
    fn japanese_status_line_fits_label_band() {
        // MainHub home_status (x00fe verify): must sit in the em line box, not scatter
        // so a ~18px label clip shreds ink into horizontal slivers.
        let mut atlas = Tier2Atlas::new();
        atlas.begin_frame();
        let size = 12.0;
        let origin_y = 100.0;
        let layout =
            atlas.layout_glyphs("サインイン済み - 公開セッションに参加", 0.0, origin_y, size);
        assert!(!layout.omitted_glyphs);
        assert!(
            layout.quads.len() >= 10,
            "expected JP ink quads, got {}",
            layout.quads.len()
        );
        let band_lo = origin_y - 4.0;
        let band_hi = origin_y + size + 4.0;
        let mut tall = 0usize;
        for q in &layout.quads {
            let bottom = q.rect[1];
            let top = bottom + q.rect[3];
            assert!(
                bottom >= band_lo && top <= band_hi,
                "glyph outside label band [{band_lo},{band_hi}]: {:?}",
                q.rect
            );
            if q.rect[3] > 6.0 {
                tall += 1;
            }
        }
        assert!(
            tall >= 10,
            "expected CJK-sized quads in band, tall={tall} / {}",
            layout.quads.len()
        );
    }

    #[test]
    fn layouts_japanese_glyphs() {
        let mut atlas = Tier2Atlas::new();
        atlas.begin_frame();
        let layout = atlas.layout_glyphs("日本語", 0.0, 0.0, 24.0);
        assert!(!layout.omitted_glyphs);
        assert!(
            layout.quads.len() >= 3,
            "expected CJK quads, got {}",
            layout.quads.len()
        );
        for q in &layout.quads {
            assert!(q.flags & FLAG_TIER2 != 0);
            assert!(q.rect[2] > 0.0 && q.rect[3] > 0.0);
            assert!(q.uv[2] > q.uv[0] && q.uv[3] > q.uv[1]);
        }
        assert!(!atlas.take_dirty().is_empty());
    }

    #[test]
    fn pinned_slots_not_evicted_until_next_frame() {
        let mut atlas = Tier2Atlas::new();
        atlas.begin_frame();
        let layout = atlas.layout_glyphs("あいうえお", 0.0, 0.0, 48.0);
        assert!(!layout.quads.is_empty());
        let n = atlas.slots.len();
        assert_eq!(atlas.unpinned_count, 0);
        assert!(
            !atlas.evict_one_unpinned(),
            "current-frame pins must block eviction"
        );
        assert_eq!(atlas.slots.len(), n);

        atlas.begin_frame();
        assert_eq!(atlas.unpinned_count, n);
        assert!(atlas.evict_one_unpinned(), "after begin_frame, LRU may run");
        assert_eq!(atlas.slots.len(), n - 1);
    }

    #[test]
    fn overflow_does_not_steal_pinned_uv_texels() {
        let mut atlas = Tier2Atlas::new();
        atlas.begin_frame();
        // Large cells to pressure the 2048² atlas within one frame.
        let first = "あいうえおかきくけこさしすせそたちつてとなにぬねのはひふへほまみむめもやゆよらりるれろわをん";
        let layout = atlas.layout_glyphs(first, 0.0, 0.0, 96.0);
        assert!(!layout.quads.is_empty());
        let snapshots: Vec<([f32; 4], u64)> = layout
            .quads
            .iter()
            .map(|q| (q.uv, region_checksum(&atlas, q.uv)))
            .collect();

        // More unique glyphs same frame — must not rewrite pinned UV regions.
        let second = "アイウエオカキクケコサシスセソタチツテトナニヌネノハヒフヘホマミムメモヤユヨラリルレロワヲン";
        let second_layout = atlas.layout_glyphs(second, 0.0, 0.0, 96.0);
        // Under pressure the second label may omit; that is the supported failure mode.
        let _ = second_layout.omitted_glyphs;

        for (uv, hash) in snapshots {
            assert_eq!(
                region_checksum(&atlas, uv),
                hash,
                "pinned UV region mutated mid-frame"
            );
        }
    }

    #[test]
    fn cache_hit_keeps_placement_without_new_dirty() {
        let mut atlas = Tier2Atlas::new();
        atlas.begin_frame();
        let a = atlas.layout_glyphs("日", 0.0, 0.0, 24.0);
        let _ = atlas.take_dirty();
        atlas.begin_frame();
        let b = atlas.layout_glyphs("日", 0.0, 0.0, 24.0);
        assert_eq!(a.quads.len(), b.quads.len());
        assert_eq!(a.quads[0].uv, b.quads[0].uv);
        assert!(atlas.take_dirty().is_empty(), "cache hit must not re-blit");
    }
}
