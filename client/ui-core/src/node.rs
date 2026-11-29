//! Opaque node identity — host decides the u32; core never interprets Dash WidgetIds.

/// Host-chosen opaque key. Carried into PaintList / HitList / GpuUiPrim.binding_id.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct NodeKey(pub u32);

impl NodeKey {
    #[inline]
    pub const fn new(id: u32) -> Self {
        Self(id)
    }

    /// Derive a child key from parent + local id (list rows, etc.).
    ///
    /// **Non-guarantee:** this is a cheap mix, not a perfect hash — collisions are
    /// possible. Hosts that need uniqueness across large lists must allocate their
    /// own `NodeKey` space (or salt) instead of relying on `child` alone.
    #[inline]
    pub const fn child(self, local: u16) -> Self {
        Self((self.0.wrapping_mul(397) ^ (local as u32)).wrapping_add(1))
    }
}
