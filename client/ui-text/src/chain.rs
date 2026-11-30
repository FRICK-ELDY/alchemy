//! Font chain mouth (foundation §9.2 / user_font_plan).

use alchemy_ui_core::FontId;

/// Bundled default (Source Sans 3 Regular). Theme `font_family` defaults here.
pub const BUNDLED_DEFAULT: FontId = FontId(0);
/// CJK fallback slot — Tier2 (`feature = "tier2"`) loads bundled Noto Sans JP (x00fe).
pub const CJK_FALLBACK_RESERVED: FontId = FontId(1);

/// Resolve order: preferred → bundled default → CJK reserved.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FontChain {
    /// Preferred face (Theme `font_family` or override).
    pub preferred: FontId,
}

impl Default for FontChain {
    fn default() -> Self {
        Self {
            preferred: BUNDLED_DEFAULT,
        }
    }
}

impl FontChain {
    pub fn with_preferred(preferred: FontId) -> Self {
        Self { preferred }
    }

    /// Walk the chain; F2.5 only the bundled default has metrics.
    pub fn resolve_for_glyph(&self, has_glyph: impl Fn(FontId) -> bool) -> FontId {
        if has_glyph(self.preferred) {
            return self.preferred;
        }
        if has_glyph(BUNDLED_DEFAULT) {
            return BUNDLED_DEFAULT;
        }
        CJK_FALLBACK_RESERVED
    }
}
