//! Text shaping contract — implementation lives in `ui-text` (foundation §9).

/// Opaque font id in the host / ui-text font chain.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct FontId(pub u16);

/// Single-line box metrics in dp (ui-text fills real values; FixedAdvance approximates).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct LineMetrics {
    pub width: f32,
    pub ascent: f32,
    pub descent: f32,
    pub line_height: f32,
}

/// SoA shaped glyph run (foundation §9).
#[derive(Clone, Debug, Default, PartialEq)]
pub struct ShapedRun {
    pub glyph_id: Vec<u16>,
    pub font_id: Vec<u16>,
    pub x: Vec<f32>,
    pub advance: Vec<f32>,
    pub cluster: Vec<u32>,
}

impl ShapedRun {
    pub fn width(&self) -> f32 {
        self.x
            .last()
            .zip(self.advance.last())
            .map(|(x, a)| x + a)
            .unwrap_or(0.0)
    }

    pub fn clear(&mut self) {
        self.glyph_id.clear();
        self.font_id.clear();
        self.x.clear();
        self.advance.clear();
        self.cluster.clear();
    }
}

/// Host / `ui-text` implements this. Core never opens font files.
pub trait TextShaper {
    fn shape(&mut self, text: &str, font_id: FontId, size_dp: f32) -> ShapedRun;

    fn measure_width(&mut self, text: &str, font_id: FontId, size_dp: f32) -> f32 {
        self.shape(text, font_id, size_dp).width()
    }

    /// Line box metrics. Default: width from [`Self::measure_width`], em box = `size_dp`.
    fn measure_line(&mut self, text: &str, font_id: FontId, size_dp: f32) -> LineMetrics {
        let size = size_dp.max(1.0);
        let width = self.measure_width(text, font_id, size);
        // Approximate 80/20 ascent/descent when the host has no real font metrics.
        let ascent = size * 0.8;
        let descent = size * 0.2;
        LineMetrics {
            width,
            ascent,
            descent,
            line_height: size,
        }
    }
}

/// Deterministic stand-in for tests / pre-ui-text: advance = 0.6 × size per Unicode scalar.
#[derive(Clone, Debug, Default)]
pub struct FixedAdvanceShaper;

impl TextShaper for FixedAdvanceShaper {
    fn shape(&mut self, text: &str, font_id: FontId, size_dp: f32) -> ShapedRun {
        let advance = size_dp * 0.6;
        let mut run = ShapedRun::default();
        let mut x = 0.0_f32;
        for (i, ch) in text.chars().enumerate() {
            run.glyph_id.push(ch as u32 as u16);
            run.font_id.push(font_id.0);
            run.x.push(x);
            run.advance.push(advance);
            run.cluster.push(i as u32);
            x += advance;
        }
        run
    }
}
