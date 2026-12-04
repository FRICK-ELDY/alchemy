//! Tier-1 UI icons (atlas slots after printable ASCII).

/// Basic UI icons, independent of Dash widget ids.
#[repr(u8)]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum IconId {
    Close = 0,
    Check = 1,
    ChevronRight = 2,
    ChevronDown = 3,
    /// Chain-link (Step1 Direct host · x0136).
    Link = 4,
    /// Server rack (Step1 Connections row · x0136).
    Server = 5,
}

impl IconId {
    #[inline]
    pub fn slot(self) -> u32 {
        crate::atlas::ICON_BASE_SLOT + u32::from(self as u8)
    }
}
