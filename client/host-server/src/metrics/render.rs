//! Prometheus text exposition rendering for [`HostMetrics`].

use std::sync::atomic::Ordering;

use super::host::{HostMetrics, TICK_LATE_THRESHOLD_MS};
use super::window::DurationPercentiles;

impl HostMetrics {
    fn render_window_gauges(
        out: &mut String,
        prefix: &str,
        help_subject: &str,
        p: Option<DurationPercentiles>,
    ) {
        let (samples, p50, p99, max) = match p {
            Some(p) => (p.count as u64, p.p50, p.p99, p.max),
            None => (0, 0, 0, 0),
        };
        out.push_str(&format!(
            "# HELP {prefix}_window_samples Rolling samples for {help_subject} p50/p99\n"
        ));
        out.push_str(&format!("# TYPE {prefix}_window_samples gauge\n"));
        out.push_str(&format!("{prefix}_window_samples {samples}\n"));
        out.push_str(&format!(
            "# HELP {prefix}_window_p50_us Rolling-window p50 of {help_subject} (µs)\n"
        ));
        out.push_str(&format!("# TYPE {prefix}_window_p50_us gauge\n"));
        out.push_str(&format!("{prefix}_window_p50_us {p50}\n"));
        out.push_str(&format!(
            "# HELP {prefix}_window_p99_us Rolling-window p99 of {help_subject} (µs)\n"
        ));
        out.push_str(&format!("# TYPE {prefix}_window_p99_us gauge\n"));
        out.push_str(&format!("{prefix}_window_p99_us {p99}\n"));
        out.push_str(&format!(
            "# HELP {prefix}_window_max_us Rolling-window max of {help_subject} (µs)\n"
        ));
        out.push_str(&format!("# TYPE {prefix}_window_max_us gauge\n"));
        out.push_str(&format!("{prefix}_window_max_us {max}\n"));
    }

    pub fn render_prometheus(&self) -> String {
        let mut out = String::with_capacity(2048);
        out.push_str(
            "# HELP alchemy_host_tick_lateness_ms Physics tick lateness vs schedule (ms)\n",
        );
        out.push_str("# TYPE alchemy_host_tick_lateness_ms gauge\n");
        out.push_str(&format!(
            "alchemy_host_tick_lateness_ms {}\n",
            self.tick_lateness_ms.load(Ordering::Relaxed)
        ));
        out.push_str(&format!(
            "# HELP alchemy_host_tick_late_total Physics ticks late by more than {TICK_LATE_THRESHOLD_MS}ms\n"
        ));
        out.push_str("# TYPE alchemy_host_tick_late_total counter\n");
        out.push_str(&format!(
            "alchemy_host_tick_late_total {}\n",
            self.tick_late_total.load(Ordering::Relaxed)
        ));
        self.tick_duration.render(
            "alchemy_host_tick_duration_us",
            "Physics tick wall time (microseconds)",
            &mut out,
        );
        Self::render_window_gauges(
            &mut out,
            "alchemy_host_tick_duration",
            "physics tick duration",
            self.tick_window_percentiles(),
        );
        self.sheet_arena_sync_duration.render(
            "alchemy_host_sheet_arena_sync_duration_us",
            "Sheet→Arena sync wall time (microseconds); separate from full tick (x0116)",
            &mut out,
        );
        Self::render_window_gauges(
            &mut out,
            "alchemy_host_sheet_arena_sync_duration",
            "Sheet→Arena sync duration",
            self.sheet_arena_sync_window_percentiles(),
        );
        out.push_str(
            "# HELP alchemy_host_sheet_arena_sync_rows_total Dirty rows copied Sheet→Arena (x0116)\n",
        );
        out.push_str("# TYPE alchemy_host_sheet_arena_sync_rows_total counter\n");
        out.push_str(&format!(
            "alchemy_host_sheet_arena_sync_rows_total {}\n",
            self.sheet_arena_sync_rows_total.load(Ordering::Relaxed)
        ));
        self.input_duration.render(
            "alchemy_host_input_duration_us",
            "zenoh-input per-sample wall time (microseconds), including early drops",
            &mut out,
        );
        Self::render_window_gauges(
            &mut out,
            "alchemy_host_input_duration",
            "zenoh-input sample duration (including early drops)",
            self.input_window_percentiles(),
        );
        let gate = self.input_gate_snapshot();
        out.push_str(
            "# HELP alchemy_host_input_accepted_total zenoh-input samples accepted into presence\n",
        );
        out.push_str("# TYPE alchemy_host_input_accepted_total counter\n");
        out.push_str(&format!(
            "alchemy_host_input_accepted_total {}\n",
            gate.accepted
        ));
        out.push_str("# HELP alchemy_host_input_leaves_total zenoh-input leave reclaim ok\n");
        out.push_str("# TYPE alchemy_host_input_leaves_total counter\n");
        out.push_str(&format!(
            "alchemy_host_input_leaves_total {}\n",
            gate.leaves
        ));
        out.push_str(
            "# HELP alchemy_host_input_dropped_auth_total zenoh-input drops (auth/decode)\n",
        );
        out.push_str("# TYPE alchemy_host_input_dropped_auth_total counter\n");
        out.push_str(&format!(
            "alchemy_host_input_dropped_auth_total {}\n",
            gate.dropped_auth
        ));
        out.push_str(
            "# HELP alchemy_host_input_dropped_non_finite_total zenoh-input drops (non-finite)\n",
        );
        out.push_str("# TYPE alchemy_host_input_dropped_non_finite_total counter\n");
        out.push_str(&format!(
            "alchemy_host_input_dropped_non_finite_total {}\n",
            gate.dropped_finite
        ));
        out.push_str(
            "# HELP alchemy_host_input_dropped_limits_total zenoh-input drops (size/limits)\n",
        );
        out.push_str("# TYPE alchemy_host_input_dropped_limits_total counter\n");
        out.push_str(&format!(
            "alchemy_host_input_dropped_limits_total {}\n",
            gate.dropped_limits
        ));
        out.push_str("# HELP alchemy_host_input_dropped_aead_total zenoh-input drops (AEAD)\n");
        out.push_str("# TYPE alchemy_host_input_dropped_aead_total counter\n");
        out.push_str(&format!(
            "alchemy_host_input_dropped_aead_total {}\n",
            gate.dropped_aead
        ));
        out.push_str("# HELP alchemy_host_input_dropped_rate_total zenoh-input drops (rate)\n");
        out.push_str("# TYPE alchemy_host_input_dropped_rate_total counter\n");
        out.push_str(&format!(
            "alchemy_host_input_dropped_rate_total {}\n",
            gate.dropped_rate
        ));
        out.push_str(
            "# HELP alchemy_host_input_dropped_full_total zenoh-input drops (presence full)\n",
        );
        out.push_str("# TYPE alchemy_host_input_dropped_full_total counter\n");
        out.push_str(&format!(
            "alchemy_host_input_dropped_full_total {}\n",
            gate.dropped_full
        ));
        out.push_str(
            "# HELP alchemy_jwks_cache_age_secs Seconds since last successful JWKS refresh\n",
        );
        out.push_str("# TYPE alchemy_jwks_cache_age_secs gauge\n");
        out.push_str(&format!(
            "alchemy_jwks_cache_age_secs{{service=\"host\"}} {}\n",
            self.jwks_cache_age_secs()
        ));
        out.push_str("# HELP alchemy_jwks_hard_stale_total JWKS hard-stale verify rejections\n");
        out.push_str("# TYPE alchemy_jwks_hard_stale_total counter\n");
        out.push_str(&format!(
            "alchemy_jwks_hard_stale_total{{service=\"host\"}} {}\n",
            self.jwks_hard_stale_total.load(Ordering::Relaxed)
        ));
        out.push_str(
            "# HELP alchemy_host_overlay_resync_abandoned_total Overlay despawn resync abandons (bounded re-fetch exhausted)\n",
        );
        out.push_str("# TYPE alchemy_host_overlay_resync_abandoned_total counter\n");
        out.push_str(&format!(
            "alchemy_host_overlay_resync_abandoned_total {}\n",
            self.overlay_resync.abandoned_total()
        ));
        out.push_str(
            "# HELP alchemy_host_overlay_resync_reconciled_total Abandoned overlay resyncs cleared by a later install / shared settle\n",
        );
        out.push_str("# TYPE alchemy_host_overlay_resync_reconciled_total counter\n");
        out.push_str(&format!(
            "alchemy_host_overlay_resync_reconciled_total {}\n",
            self.overlay_resync.reconciled_total()
        ));
        out.push_str(
            "# HELP alchemy_host_overlay_resync_outstanding Entity ids still awaiting overlay despawn resync converge\n",
        );
        out.push_str("# TYPE alchemy_host_overlay_resync_outstanding gauge\n");
        out.push_str(&format!(
            "alchemy_host_overlay_resync_outstanding {}\n",
            self.overlay_resync.outstanding_len()
        ));
        out
    }
}
