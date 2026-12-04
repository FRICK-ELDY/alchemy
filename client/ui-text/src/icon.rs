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
    /// House (bottom Home · x0141).
    Home = 6,
    /// Cube (bottom Inventory · x0141).
    Inventory = 7,
    /// Globe (bottom Worlds / Room · x0141).
    Public = 8,
    /// Gear (bottom Settings · x0141).
    Settings = 9,
    /// Power / Exit (bottom Exit · x0141).
    Power = 10,
    /// Signal arcs (bottom Streaming mock · x0141).
    Wifi = 11,
    /// Shopping bag (My Shop mock · x0141).
    Shop = 12,
    /// Storefront / Market bag (Market mock · x0141).
    Market = 13,
}

impl IconId {
    #[inline]
    pub fn slot(self) -> u32 {
        crate::atlas::ICON_BASE_SLOT + u32::from(self as u8)
    }
}
