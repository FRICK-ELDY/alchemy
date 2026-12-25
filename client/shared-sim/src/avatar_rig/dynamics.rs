//! Per-secondary-bone dynamics parameters (VRM `stiffness` / `dragForce` / `gravityPower` /
//! `gravityDir`).
//!
//! # Guarantees
//! - [`SecondaryBoneDynamics::validated`] rejects non-finite or out-of-range values
//!   fail-closed (`None`); it never silently clamps.
//! - `gravity_dir` is normalized on acceptance, so the integrator never sees a zero vector.
//!
//! # Non-guarantees
//! - Per-bone mass, wind, angular limits, or collision. The rig stays a rigid-length chain
//!   with a soft rest-pose pull (`stiffness`); the pull uses the rest offset in world space,
//!   so it does not follow the anchor's rotation.

/// Reference rate for [`SecondaryBoneDynamics::damping`]: the drag fraction is applied per
/// `1 / DRAG_REFERENCE_HZ` seconds, independent of substep count.
pub const DRAG_REFERENCE_HZ: f32 = 60.0;

/// Rest-pose restoring force per unit VRM `stiffness` (N/m, unit bone mass).
///
/// Tuned near critical damping for VRM defaults (`stiffness = 1.0`, `damping = 0.4`):
/// ω = √250 ≈ 15.8 rad/s (~2.5 Hz) vs drag decay γ ≈ 30.6 /s ⇒ ζ = γ / (2ω) ≈ 0.97.
pub const REST_POSE_STIFFNESS_N_PER_M: f32 = 250.0;

/// Upper bound on VRM `stiffness` accepted by [`SecondaryBoneDynamics::validated`].
/// Keeps `stiffness × REST_POSE_STIFFNESS_N_PER_M` far from f32 overflow (fail-closed above).
pub const MAX_STIFFNESS: f32 = 1000.0;

/// Upper bound on `gravity_power` accepted by [`SecondaryBoneDynamics::validated`].
pub const MAX_GRAVITY_POWER: f32 = 100.0;

/// Verlet dynamics for one secondary bone.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct SecondaryBoneDynamics {
    /// Rest-pose restoring strength (VRM `stiffness`, `>= 0.0`). `0.0` means no restoring pull.
    pub stiffness: f32,
    /// Velocity drag in `[0.0, 1.0]`: fraction of velocity lost per `1 / DRAG_REFERENCE_HZ` s.
    pub damping: f32,
    /// Multiplier on the world gravity **magnitude**, `>= 0.0`. `0.0` means the bone does not sag.
    pub gravity_power: f32,
    /// Gravity direction for this bone (`gravityDir`). Normalized by [`Self::validated`].
    pub gravity_dir: [f32; 3],
}

impl Default for SecondaryBoneDynamics {
    /// Legacy behaviour of [`super::AvatarRigBuffer::push_secondary`]: no restoring pull, no
    /// drag, full gravity down.
    fn default() -> Self {
        Self {
            stiffness: 0.0,
            damping: 0.0,
            gravity_power: 1.0,
            gravity_dir: [0.0, -1.0, 0.0],
        }
    }
}

impl SecondaryBoneDynamics {
    /// Returns a copy with `gravity_dir` normalized, or `None` if any field is invalid.
    pub(crate) fn validated(self) -> Option<Self> {
        if !self.stiffness.is_finite() || !(0.0..=MAX_STIFFNESS).contains(&self.stiffness) {
            return None;
        }
        if !self.damping.is_finite() || !(0.0..=1.0).contains(&self.damping) {
            return None;
        }
        if !self.gravity_power.is_finite()
            || !(0.0..=MAX_GRAVITY_POWER).contains(&self.gravity_power)
        {
            return None;
        }
        let [x, y, z] = self.gravity_dir;
        if !(x.is_finite() && y.is_finite() && z.is_finite()) {
            return None;
        }
        let len_sq = x * x + y * y + z * z;
        if !(len_sq.is_finite() && len_sq > 1e-12) {
            return None;
        }
        let inv = 1.0 / len_sq.sqrt();
        Some(Self {
            gravity_dir: [x * inv, y * inv, z * inv],
            ..self
        })
    }
}

#[cfg(test)]
mod tests {
    use super::SecondaryBoneDynamics;

    #[test]
    fn validated_normalizes_dir_and_rejects_bad_values() {
        let ok = SecondaryBoneDynamics {
            stiffness: 1.0,
            damping: 0.4,
            gravity_power: 0.0,
            gravity_dir: [0.0, -2.0, 0.0],
        }
        .validated();
        let Some(ok) = ok else {
            panic!("valid dynamics must be accepted");
        };
        assert_eq!(ok.gravity_dir, [0.0, -1.0, 0.0]);

        let base = SecondaryBoneDynamics::default();
        assert!(SecondaryBoneDynamics {
            stiffness: -0.1,
            ..base
        }
        .validated()
        .is_none());
        assert!(SecondaryBoneDynamics {
            stiffness: f32::NAN,
            ..base
        }
        .validated()
        .is_none());
        assert!(SecondaryBoneDynamics {
            damping: 1.5,
            ..base
        }
        .validated()
        .is_none());
        assert!(SecondaryBoneDynamics {
            damping: f32::NAN,
            ..base
        }
        .validated()
        .is_none());
        assert!(SecondaryBoneDynamics {
            gravity_power: -0.1,
            ..base
        }
        .validated()
        .is_none());
        assert!(SecondaryBoneDynamics {
            gravity_power: f32::INFINITY,
            ..base
        }
        .validated()
        .is_none());
        assert!(SecondaryBoneDynamics {
            gravity_dir: [0.0; 3],
            ..base
        }
        .validated()
        .is_none());
    }
}
