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
    let layout = atlas.layout_glyphs("サインイン済み - 公開セッションに参加", 0.0, origin_y, size);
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
