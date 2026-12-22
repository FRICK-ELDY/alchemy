use std::collections::BTreeSet;
use std::time::{Duration, Instant};

use super::{
    BootAuthMode, BootInputKind, BootJwksOutcome, BootRestoreKind, BootSpan, BootSurfaceKind,
    BootTiming,
};

#[test]
fn missing_values_are_never_recorded_as_zero() -> Result<(), Box<dyn std::error::Error>> {
    let t0 = Instant::now();
    let timing = BootTiming::with_t0(t0);
    let snap = timing.snapshot();

    assert!(snap.t_present_ms.is_none());
    assert!(snap.t_menu_ms.is_none());
    assert!(snap.t_touch_ms.is_none());
    assert!(snap.t_first_input_ms.is_none());
    assert!(snap.prefs_vault.is_none());
    assert!(snap.operator_restore.is_none());
    assert!(snap.jwks_refresh.is_none());
    assert!(snap.surface_setup.is_none());
    assert!(snap.window_create.is_none());
    assert!(snap.gpu_init.is_none());
    assert!(snap.wgpu_device_init.is_none());
    assert!(snap.gpu_pipelines_init.is_none());
    assert!(snap.ui_initial_rebuild.is_none());
    assert!(snap.first_render.is_none());

    let line = timing.format_log_line();
    for key in [
        "first_input_kind=missing",
        "t_present_ms=missing",
        "t_menu_ms=missing",
        "t_touch_ms=missing",
        "t_first_input_ms=missing",
        "prefs_vault_ms=missing",
        "operator_restore_ms=missing",
        "jwks_refresh_ms=missing",
        "surface_setup_ms=missing",
        "window_create_ms=missing",
        "gpu_init_ms=missing",
        "wgpu_device_ms=missing",
        "gpu_pipelines_ms=missing",
        "ui_rebuild_ms=missing",
        "first_render_ms=missing",
    ] {
        assert!(line.contains(key), "expected `{key}` in log line: {line}");
    }
    assert!(
        !line.contains("=0.000") && !line.contains("=0 "),
        "missing values must not be formatted as 0: {line}"
    );

    let json: serde_json::Value = serde_json::from_str(&timing.to_json_pretty()?)?;
    for field in [
        "t_present_ms",
        "t_menu_ms",
        "t_touch_ms",
        "t_first_input_ms",
        "prefs_vault",
        "operator_restore",
        "jwks_refresh",
        "surface_setup",
        "window_create",
        "gpu_init",
        "wgpu_device_init",
        "gpu_pipelines_init",
        "ui_initial_rebuild",
        "first_render",
    ] {
        assert!(
            json.get(field).is_some_and(serde_json::Value::is_null),
            "JSON field `{field}` must be null when unrecorded: {json}"
        );
    }
    Ok(())
}

#[test]
fn single_clock_records_spans_milestones_and_touch_extension(
) -> Result<(), Box<dyn std::error::Error>> {
    let t0 = Instant::now();
    let timing = BootTiming::with_t0(t0);
    timing.set_auth_mode(BootAuthMode::Ui);
    timing.set_restore_kind(BootRestoreKind::Restored);
    timing.set_jwks_outcome(BootJwksOutcome::Ok);
    timing.set_surface_kind(BootSurfaceKind::Desktop);

    // Split PrefsVault into two segments without changing boot order.
    timing.add_span_segment_at(
        BootSpan::PrefsVault,
        t0 + Duration::from_millis(2),
        t0 + Duration::from_millis(7),
    );
    timing.add_span_segment_at(
        BootSpan::PrefsVault,
        t0 + Duration::from_millis(12),
        t0 + Duration::from_millis(15),
    );
    timing.record_span_at(
        BootSpan::OperatorRestore,
        t0 + Duration::from_millis(15),
        t0 + Duration::from_millis(115),
    );
    timing.record_span_at(
        BootSpan::JwksRefresh,
        t0 + Duration::from_millis(115),
        t0 + Duration::from_millis(140),
    );
    timing.record_span_at(
        BootSpan::GpuInit,
        t0 + Duration::from_millis(150),
        t0 + Duration::from_millis(350),
    );
    assert!(timing.mark_present_at(t0 + Duration::from_millis(380)));
    assert!(!timing.mark_present_at(t0 + Duration::from_millis(999)));
    assert!(timing.mark_menu_ready_at(t0 + Duration::from_millis(385)));
    assert!(!timing.mark_menu_ready_at(t0 + Duration::from_millis(999)));
    assert!(timing.mark_touch_ready_at(t0 + Duration::from_millis(410)));
    assert!(!timing.mark_touch_ready_at(t0 + Duration::from_millis(999)));
    assert!(timing.mark_first_input_at(BootInputKind::Pointer, t0 + Duration::from_millis(520)));
    assert!(!timing.mark_first_input_at(BootInputKind::Keyboard, t0 + Duration::from_millis(900)));

    let snap = timing.snapshot();
    let prefs = snap.prefs_vault.ok_or("prefs_vault missing")?;
    assert!((prefs.start_ms - 2.0).abs() < 0.01);
    assert!((prefs.duration_ms - 8.0).abs() < 0.01);

    let restore = snap.operator_restore.ok_or("operator_restore missing")?;
    assert!((restore.duration_ms - 100.0).abs() < 0.01);

    assert_eq!(snap.t_present_ms, Some(380.0));
    assert_eq!(snap.t_menu_ms, Some(385.0));
    assert_eq!(snap.t_touch_ms, Some(410.0));
    assert_eq!(snap.t_first_input_ms, Some(520.0));
    assert_eq!(snap.first_input_kind, Some(BootInputKind::Pointer));
    // Unrecorded spans stay missing even when other spans are populated.
    assert!(snap.window_create.is_none());
    Ok(())
}

#[test]
fn output_contains_no_credentials_input_text_or_connection_history(
) -> Result<(), Box<dyn std::error::Error>> {
    let t0 = Instant::now();
    let timing = BootTiming::with_t0(t0);
    timing.set_auth_mode(BootAuthMode::Ui);
    timing.set_restore_kind(BootRestoreKind::Blocked);
    timing.set_jwks_outcome(BootJwksOutcome::Err);
    timing.set_surface_kind(BootSurfaceKind::Desktop);
    timing.record_span_at(
        BootSpan::PrefsVault,
        t0 + Duration::from_millis(1),
        t0 + Duration::from_millis(4),
    );
    timing.mark_present_at(t0 + Duration::from_millis(50));
    timing.mark_menu_ready_at(t0 + Duration::from_millis(55));
    timing.mark_first_input_at(BootInputKind::Keyboard, t0 + Duration::from_millis(120));

    let line = timing.format_log_line();
    let json_text = timing.to_json_pretty()?;

    // Schema allowlist: no free-form string fields exist in the serialized snapshot.
    let parsed: serde_json::Value = serde_json::from_str(&json_text)?;
    let obj = parsed.as_object().ok_or("snapshot must be JSON object")?;
    let expected_keys: BTreeSet<&str> = [
        "schema_version",
        "auth_mode",
        "restore_kind",
        "jwks_outcome",
        "surface_kind",
        "first_input_kind",
        "t_present_ms",
        "t_menu_ms",
        "t_touch_ms",
        "t_first_input_ms",
        "prefs_vault",
        "operator_restore",
        "jwks_refresh",
        "surface_setup",
        "window_create",
        "gpu_init",
        "wgpu_device_init",
        "gpu_pipelines_init",
        "ui_initial_rebuild",
        "first_render",
    ]
    .into_iter()
    .collect();
    let actual_keys: BTreeSet<&str> = obj.keys().map(String::as_str).collect();
    assert_eq!(actual_keys, expected_keys);

    // Every string value must come exclusively from the closed enum vocabulary.
    let allowed_strings: BTreeSet<&str> = [
        "silent",
        "ui",
        "skipped",
        "restored",
        "blocked",
        "vault_empty",
        "failed",
        "halted_mismatch",
        "ok",
        "err",
        "deferred",
        "desktop",
        "openxr",
        "xr_emulator",
        "pointer",
        "keyboard",
    ]
    .into_iter()
    .collect();
    for (k, v) in obj {
        if let Some(s) = v.as_str() {
            assert!(
                allowed_strings.contains(s),
                "unexpected string value `{s}` in field `{k}`"
            );
        }
    }

    // Explicitly verify forbidden sensitive substrings never appear.
    for forbidden in [
        "http://",
        "https://",
        "Bearer ",
        "refresh_token",
        "password",
        "secret",
        "frick-eldy",
        "localhost",
        "127.0.0.1",
        "username",
        "operator_id",
        "room_id",
    ] {
        assert!(
            !line.contains(forbidden) && !json_text.contains(forbidden),
            "forbidden sensitive pattern `{forbidden}` found in boot timing output"
        );
    }
    Ok(())
}

#[test]
fn write_json_to_persists_valid_snapshot_with_null_missing(
) -> Result<(), Box<dyn std::error::Error>> {
    let dir = std::env::temp_dir().join(format!("alchemy_boot_timing_test_{}", std::process::id()));
    let file = dir.join("snapshot.json");
    let t0 = Instant::now();
    let timing = BootTiming::with_t0(t0);
    timing.mark_present_at(t0 + Duration::from_millis(42));
    timing.write_json_to(&file)?;

    let raw = std::fs::read_to_string(&file)?;
    let _ = std::fs::remove_dir_all(&dir);
    let parsed: serde_json::Value = serde_json::from_str(&raw)?;
    assert_eq!(parsed["t_present_ms"], serde_json::json!(42.0));
    assert!(parsed["t_menu_ms"].is_null());
    assert!(parsed["t_touch_ms"].is_null());
    Ok(())
}

#[test]
fn deferred_jwks_outcome_serializes_in_log_and_json() -> Result<(), Box<dyn std::error::Error>> {
    let timing = BootTiming::with_t0(Instant::now());
    timing.set_jwks_outcome(BootJwksOutcome::Deferred);

    let line = timing.format_log_line();
    assert!(
        line.contains("jwks=deferred"),
        "expected `jwks=deferred` in log line: {line}"
    );
    let parsed: serde_json::Value = serde_json::from_str(&timing.to_json_pretty()?)?;
    assert_eq!(parsed["jwks_outcome"], serde_json::json!("deferred"));
    Ok(())
}

#[test]
fn deferred_restore_kind_serializes_in_log_and_json() -> Result<(), Box<dyn std::error::Error>> {
    let timing = BootTiming::with_t0(Instant::now());
    timing.set_restore_kind(BootRestoreKind::Deferred);

    let line = timing.format_log_line();
    assert!(
        line.contains("restore=deferred"),
        "expected `restore=deferred` in log line: {line}"
    );
    let parsed: serde_json::Value = serde_json::from_str(&timing.to_json_pretty()?)?;
    assert_eq!(parsed["restore_kind"], serde_json::json!("deferred"));
    Ok(())
}
