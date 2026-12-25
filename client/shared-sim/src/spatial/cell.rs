//! World delivery / simulation cell coordinates (`CellId`, center-origin partitioning).
//!
//! Guarantees:
//! - Cell `i` is centered at `i * CELL_SIZE_M` (`f64` 2-tier cell origin contract);
//!   nominal local coordinates lie in `[-CELL_SIZE_M / 2, CELL_SIZE_M / 2)`.
//! - [`CellId::should_cross_cell`] applies [`CELL_HYSTERESIS_M`] to avoid boundary flap.
//!
//! Non-guarantees:
//! - Zenoh key formatting (owned by `alchemy-protocol::frame_cell_key`).
//! - Multi-cell entity directory storage.

/// Cell edge length in meters (local coords nominally in `[-32, 32)`).
pub const CELL_SIZE_M: f64 = 64.0;

/// Hysteresis margin in meters: cross when `|local| > CELL_SIZE_M / 2 + CELL_HYSTERESIS_M`.
pub const CELL_HYSTERESIS_M: f32 = 2.0;

/// World cell id (shared by spatial interest delivery cells and 2-tier `f64` cell origins).
///
/// Cell `i` is centered at `i * CELL_SIZE_M`; local coords are `world - origin` in `[-32, 32)`.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct CellId(pub [i32; 3]);

impl CellId {
    /// Center-origin partitioning: `floor((v + 32) / 64)`.
    #[inline]
    fn axis_from_world(v: f64) -> i32 {
        let half = CELL_SIZE_M * 0.5;
        ((v + half) / CELL_SIZE_M).floor() as i32
    }

    /// Quantize a world `f64` coordinate into its enclosing [`CellId`].
    pub fn from_world_f64(x: f64, y: f64, z: f64) -> Self {
        Self([
            Self::axis_from_world(x),
            Self::axis_from_world(y),
            Self::axis_from_world(z),
        ])
    }

    /// Cell center in world `f64` coordinates.
    pub fn origin_f64(self) -> [f64; 3] {
        [
            f64::from(self.0[0]) * CELL_SIZE_M,
            f64::from(self.0[1]) * CELL_SIZE_M,
            f64::from(self.0[2]) * CELL_SIZE_M,
        ]
    }

    /// Decide whether local coords relative to `self` should move to a neighbor cell (hysteresis).
    pub fn should_cross_cell(self, local: [f32; 3]) -> Option<CellId> {
        let half = (CELL_SIZE_M as f32) * 0.5;
        let limit = half + CELL_HYSTERESIS_M;
        let mut next = self.0;
        let mut crossed = false;
        for i in 0..3 {
            if local[i] > limit {
                next[i] = next[i].saturating_add(1);
                crossed = true;
            } else if local[i] < -limit {
                next[i] = next[i].saturating_sub(1);
                crossed = true;
            }
        }
        if crossed {
            Some(CellId(next))
        } else {
            None
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn from_world_uses_center_origin() {
        assert_eq!(CellId::from_world_f64(-10.0, 0.0, 0.0), CellId([0, 0, 0]));
        assert_eq!(CellId::from_world_f64(0.0, 0.0, 0.0), CellId([0, 0, 0]));
        assert_eq!(CellId::from_world_f64(31.9, 0.0, 0.0), CellId([0, 0, 0]));
        assert_eq!(CellId::from_world_f64(32.0, 0.0, 0.0), CellId([1, 0, 0]));
        assert_eq!(CellId::from_world_f64(-32.0, 0.0, 0.0), CellId([0, 0, 0]));
        assert_eq!(CellId::from_world_f64(-32.1, 0.0, 0.0), CellId([-1, 0, 0]));
        assert_eq!(CellId([1, 0, 0]).origin_f64()[0], 64.0);
    }

    #[test]
    fn hysteresis_avoids_flap_near_boundary() {
        let cell = CellId([0, 0, 0]);
        assert!(cell.should_cross_cell([30.0, 0.0, 0.0]).is_none());
        assert!(cell.should_cross_cell([33.0, 0.0, 0.0]).is_none());
        assert_eq!(
            cell.should_cross_cell([35.0, 0.0, 0.0]),
            Some(CellId([1, 0, 0]))
        );
    }
}
