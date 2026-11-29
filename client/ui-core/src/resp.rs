//! Responsive panel size, breakpoints, and density (foundation §5.3 · §7).

/// Layout density — raises minimum hit / text; does not change structure.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Density {
    /// Desktop: 1dp = 1 logical px; min hit 24dp.
    Compact,
    /// Large desktop / touch: min hit 40dp.
    Comfortable,
    /// XR: 1dp = 1 dmm; min hit 44dmm.
    Vr,
}

impl Density {
    pub fn min_hit_dp(self) -> f32 {
        match self {
            Self::Compact => 24.0,
            Self::Comfortable => 40.0,
            Self::Vr => 44.0,
        }
    }

    pub fn min_text_dp(self) -> f32 {
        match self {
            Self::Compact => 12.0,
            Self::Comfortable => 14.0,
            Self::Vr => 16.0,
        }
    }
}

/// Panel size in dp (not fixed 960×540).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct PanelSize {
    pub w_dp: f32,
    pub h_dp: f32,
}

impl PanelSize {
    pub const fn new(w_dp: f32, h_dp: f32) -> Self {
        Self { w_dp, h_dp }
    }

    pub fn breakpoint(self) -> Breakpoint {
        Breakpoint::from_width(self.w_dp)
    }
}

/// Tailwind-like breakpoints on panel width (foundation §7).
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum Breakpoint {
    Base,
    Sm,
    Md,
    Lg,
    Xl,
}

impl Breakpoint {
    pub fn from_width(w_dp: f32) -> Self {
        if w_dp >= 1280.0 {
            Self::Xl
        } else if w_dp >= 1024.0 {
            Self::Lg
        } else if w_dp >= 768.0 {
            Self::Md
        } else if w_dp >= 640.0 {
            Self::Sm
        } else {
            Self::Base
        }
    }
}

/// Responsive value resolved by panel breakpoint.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Resp<T> {
    pub base: T,
    pub sm: Option<T>,
    pub md: Option<T>,
    pub lg: Option<T>,
    pub xl: Option<T>,
}

impl<T: Copy> Resp<T> {
    pub const fn new(base: T) -> Self {
        Self {
            base,
            sm: None,
            md: None,
            lg: None,
            xl: None,
        }
    }

    pub fn resolve(self, bp: Breakpoint) -> T {
        match bp {
            Breakpoint::Xl => self
                .xl
                .or(self.lg)
                .or(self.md)
                .or(self.sm)
                .unwrap_or(self.base),
            Breakpoint::Lg => self.lg.or(self.md).or(self.sm).unwrap_or(self.base),
            Breakpoint::Md => self.md.or(self.sm).unwrap_or(self.base),
            Breakpoint::Sm => self.sm.unwrap_or(self.base),
            Breakpoint::Base => self.base,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn breakpoint_ladder() {
        assert_eq!(Breakpoint::from_width(100.0), Breakpoint::Base);
        assert_eq!(Breakpoint::from_width(640.0), Breakpoint::Sm);
        assert_eq!(Breakpoint::from_width(800.0), Breakpoint::Md);
        assert_eq!(Breakpoint::from_width(1100.0), Breakpoint::Lg);
        assert_eq!(Breakpoint::from_width(1400.0), Breakpoint::Xl);
    }

    #[test]
    fn resp_falls_back() {
        let r = Resp {
            base: 1,
            sm: Some(2),
            md: None,
            lg: Some(4),
            xl: None,
        };
        assert_eq!(r.resolve(Breakpoint::Base), 1);
        assert_eq!(r.resolve(Breakpoint::Sm), 2);
        assert_eq!(r.resolve(Breakpoint::Md), 2);
        assert_eq!(r.resolve(Breakpoint::Lg), 4);
        assert_eq!(r.resolve(Breakpoint::Xl), 4);
    }
}
