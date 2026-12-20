//! Per-hand laser smoothing, magnetic stickiness, and trigger press-lock state.
//!
//! Guarantees: angle-modulated direction smoothing and sticky UV lock without heap allocations.
//! Non-guarantees: Inspector POS scrub UV tracking or tip cursor mesh rendering.

use super::config::InteractionLaserConfig;

/// Per-hand laser runtime state (wired fields only).
#[derive(Clone, Debug)]
pub struct HandLaserState {
    pub smoothed_dir: [f32; 3],
    pub sticky_target_binding: u32,
    pub sticky_rect_px: [f32; 4],
    pub locked_uv_px: [f32; 2],
    pub prev_trigger_val: f32,
    pub press_lock_timer: f32,
}

impl Default for HandLaserState {
    fn default() -> Self {
        Self {
            smoothed_dir: [0.0, 0.0, -1.0],
            sticky_target_binding: 0,
            sticky_rect_px: [0.0; 4],
            locked_uv_px: [0.0; 2],
            prev_trigger_val: 0.0,
            press_lock_timer: 0.0,
        }
    }
}

impl HandLaserState {
    /// Instantly align smoothed aim with `dir` (Lens open snap; skip converge lag).
    pub fn snap_direction(&mut self, dir: [f32; 3]) {
        let len_sq = dir[0] * dir[0] + dir[1] * dir[1] + dir[2] * dir[2];
        if len_sq < 1e-12 {
            self.smoothed_dir = [0.0, 0.0, -1.0];
            return;
        }
        let inv = 1.0 / len_sq.sqrt();
        self.smoothed_dir = [dir[0] * inv, dir[1] * inv, dir[2] * inv];
        self.press_lock_timer = 0.0;
        self.sticky_target_binding = 0;
    }

    /// Angle-modulated smoothing (architecture §4.4).
    ///
    /// `laser_smooth_speed <= 0` snaps to `raw_dir` (Alchemy: no aim lag / passthrough).
    pub fn update_smoothed_direction(
        &mut self,
        raw_dir: [f32; 3],
        cfg: &InteractionLaserConfig,
        dt: f32,
    ) -> [f32; 3] {
        if cfg.laser_smooth_speed <= 0.0 {
            // Passthrough only — do not clear stickiness / press-lock (unlike `snap_direction`).
            let len_sq =
                raw_dir[0] * raw_dir[0] + raw_dir[1] * raw_dir[1] + raw_dir[2] * raw_dir[2];
            if len_sq < 1e-12 {
                self.smoothed_dir = [0.0, 0.0, -1.0];
            } else {
                let inv = 1.0 / len_sq.sqrt();
                self.smoothed_dir = [raw_dir[0] * inv, raw_dir[1] * inv, raw_dir[2] * inv];
            }
            return self.smoothed_dir;
        }

        let dot = (self.smoothed_dir[0] * raw_dir[0]
            + self.smoothed_dir[1] * raw_dir[1]
            + self.smoothed_dir[2] * raw_dir[2])
            .clamp(-1.0, 1.0);
        let angle_deg = dot.acos().to_degrees();

        let span = (cfg.modulate_end_angle_deg - cfg.modulate_start_angle_deg).max(0.001);
        let t_mod = ((angle_deg - cfg.modulate_start_angle_deg) / span).clamp(0.0, 1.0);
        let boost = 1.0 + (cfg.modulate_speed_multiplier - 1.0) * t_mod.powf(cfg.modulate_exponent);
        let eff_speed = cfg.laser_smooth_speed * boost;

        let alpha = 1.0 - (-eff_speed * dt).exp();
        let nx = self.smoothed_dir[0] + (raw_dir[0] - self.smoothed_dir[0]) * alpha;
        let ny = self.smoothed_dir[1] + (raw_dir[1] - self.smoothed_dir[1]) * alpha;
        let nz = self.smoothed_dir[2] + (raw_dir[2] - self.smoothed_dir[2]) * alpha;
        let len_inv = 1.0 / (nx * nx + ny * ny + nz * nz).sqrt().max(1e-6);

        self.smoothed_dir = [nx * len_inv, ny * len_inv, nz * len_inv];
        self.smoothed_dir
    }

    /// Stickiness + trigger press-lock. Returns `(uv_px, binding_id)`.
    pub fn apply_stickiness_and_press_lock(
        &mut self,
        raw_uv_px: [f32; 2],
        hovered_binding: u32,
        hovered_rect: [f32; 4],
        trigger_analog: f32,
        cfg: &InteractionLaserConfig,
        dt: f32,
    ) -> ([f32; 2], u32) {
        let d_trig = trigger_analog - self.prev_trigger_val;
        self.prev_trigger_val = trigger_analog;

        if self.press_lock_timer > 0.0 {
            self.press_lock_timer = (self.press_lock_timer - dt).max(0.0);
            return (self.locked_uv_px, self.sticky_target_binding);
        }

        // Resolve the current frame's target (direct hover wins over prior margin;
        // expanded margin only holds when drifting into empty space `hovered_binding == 0`).
        let (resolved_uv, resolved_binding) = if hovered_binding != 0 {
            self.sticky_target_binding = hovered_binding;
            self.sticky_rect_px = hovered_rect;
            self.locked_uv_px = raw_uv_px;
            (raw_uv_px, hovered_binding)
        } else if self.sticky_target_binding != 0 && cfg.laser_stickiness > 0.0 {
            let margin = cfg.laser_stickiness * 24.0;
            let [rx, ry, rw, rh] = self.sticky_rect_px;
            let in_expanded = raw_uv_px[0] >= rx - margin
                && raw_uv_px[0] <= rx + rw + margin
                && raw_uv_px[1] >= ry - margin
                && raw_uv_px[1] <= ry + rh + margin;

            if in_expanded {
                let k = cfg.laser_stickiness * 0.65;
                let cx = raw_uv_px[0].clamp(rx, rx + rw);
                let cy = raw_uv_px[1].clamp(ry, ry + rh);
                let uv = [
                    raw_uv_px[0] + (cx - raw_uv_px[0]) * k,
                    raw_uv_px[1] + (cy - raw_uv_px[1]) * k,
                ];
                self.locked_uv_px = uv;
                (uv, self.sticky_target_binding)
            } else {
                self.sticky_target_binding = 0;
                (raw_uv_px, 0)
            }
        } else {
            self.sticky_target_binding = 0;
            (raw_uv_px, 0)
        };

        // Engage 150ms press-lock on trigger rising edge only when a target is actively resolved.
        if trigger_analog > 0.08 && d_trig > 0.01 && resolved_binding != 0 {
            self.press_lock_timer = 0.15;
            self.locked_uv_px = resolved_uv;
        }

        (resolved_uv, resolved_binding)
    }

    /// Clears sticky hover / press-lock target without resetting `smoothed_dir`.
    pub fn clear_stickiness(&mut self) {
        self.sticky_target_binding = 0;
        self.sticky_rect_px = [0.0; 4];
        self.press_lock_timer = 0.0;
    }

    /// Synchronizes `prev_trigger_val` on frames that bypass `apply_stickiness_and_press_lock`
    /// (board miss, slider drag, keyboard/candidates) so rising-edge detection never goes stale (#556).
    pub fn sync_trigger(&mut self, trigger_analog: f32) {
        self.prev_trigger_val = trigger_analog;
    }

    /// Returns true while trigger press-lock is actively holding a sticky target (#556).
    #[must_use]
    pub fn is_press_locked(&self) -> bool {
        self.press_lock_timer > 0.0 && self.sticky_target_binding != 0
    }

    /// Clamps `uv_px` inside the active `sticky_rect_px` so UI hit-tests never miss
    /// while magnetic stickiness or trigger press-lock holds a target (#556).
    ///
    /// Returns `uv_px` unchanged when no sticky target is active or the rect is degenerate.
    #[must_use]
    pub fn clamp_uv_to_sticky_rect(&self, uv_px: [f32; 2]) -> [f32; 2] {
        if self.sticky_target_binding == 0 {
            return uv_px;
        }
        let [rx, ry, rw, rh] = self.sticky_rect_px;
        if !rx.is_finite()
            || !ry.is_finite()
            || !rw.is_finite()
            || !rh.is_finite()
            || rw <= 0.0
            || rh <= 0.0
        {
            return uv_px;
        }
        // Inset slightly because `Rect::contains` uses half-open `< x + w` / `< y + h`.
        let inset_x = (rw * 0.25).min(0.5);
        let inset_y = (rh * 0.25).min(0.5);
        [
            uv_px[0].clamp(rx + inset_x, rx + rw - inset_x),
            uv_px[1].clamp(ry + inset_y, ry + rh - inset_y),
        ]
    }
}
