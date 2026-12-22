//! Localized JA/EN copy for connection-status and operator-verification UI (s-993).
//!
//! Guarantees:
//! - Separates transport/check phase labels from s-966 operator-verification labels.
//! - Never maps `Unknown` to "Offline" / "オフライン", never claims `/health` "All systems
//!   operational", and never formats online/friend counts.
//! - Never translates proper nouns, operator display names, handle domains, or endpoint URLs.
//!
//! Non-guarantees:
//! - Full-application localization outside connection-status UI.

use super::gateway_i18n::translate_or_fallback;
use super::state::{ConnectionPhase, ConnectionStatusState, OperatorVerificationStatus};
use crate::prefs::operator::GatewayLocale;

#[inline]
fn tr(locale: GatewayLocale, ja: &'static str, en: &'static str) -> &'static str {
    translate_or_fallback(locale, ja, en)
}

/// Compact chip label for `list_row_ex` / `status_chip`.
///
/// Guarantees: `Unknown` never says "Offline" / "オフライン", and `Verified` states operator
/// verification rather than claiming full-system `/health` availability.
pub(crate) fn chip_label(locale: GatewayLocale, status: &ConnectionStatusState) -> &'static str {
    match status.phase {
        ConnectionPhase::Unknown => tr(locale, "未確認", "Status unknown"),
        ConnectionPhase::Checking => tr(locale, "確認中...", "Checking..."),
        ConnectionPhase::Retrying => tr(locale, "再試行中...", "Retrying..."),
        ConnectionPhase::Unreachable => tr(locale, "応答なし", "No response"),
        ConnectionPhase::Checked => match &status.verification {
            OperatorVerificationStatus::Verified { .. } => {
                tr(locale, "運営確認済み", "Operator verified")
            }
            OperatorVerificationStatus::Mismatch { .. } => {
                tr(locale, "運営不一致", "Operator mismatch")
            }
            OperatorVerificationStatus::Unconfirmed { .. } => {
                tr(locale, "運営未確認", "Operator unconfirmed")
            }
            OperatorVerificationStatus::Failure { .. } => tr(locale, "応答なし", "No response"),
            OperatorVerificationStatus::Unknown => tr(locale, "未確認", "Status unknown"),
        },
    }
}

/// Separated connection-phase line (distinct from operator verification).
pub(crate) fn phase_line(locale: GatewayLocale, phase: ConnectionPhase, retries: u32) -> String {
    let prefix = tr(locale, "接続状態", "Connection");
    let state = match phase {
        ConnectionPhase::Unknown => tr(locale, "未確認", "Unknown"),
        ConnectionPhase::Checking => tr(locale, "接続先を確認中...", "Checking server..."),
        ConnectionPhase::Retrying => tr(locale, "再試行中...", "Retrying..."),
        ConnectionPhase::Unreachable => tr(locale, "応答なし", "No response"),
        ConnectionPhase::Checked => tr(locale, "応答あり", "Responded"),
    };
    if phase == ConnectionPhase::Retrying && retries > 0 {
        format!("{prefix}: {state} (#{retries})")
    } else {
        format!("{prefix}: {state}")
    }
}

/// Separated s-966 operator-verification line (distinct from transport/busy phase).
pub(crate) fn verification_line(
    locale: GatewayLocale,
    verification: &OperatorVerificationStatus,
) -> String {
    let prefix = tr(locale, "運営照合", "Operator check");
    match verification {
        OperatorVerificationStatus::Unknown => {
            format!("{prefix}: {}", tr(locale, "未確認", "Not checked"))
        }
        OperatorVerificationStatus::Verified {
            display_name,
            handle_domain,
        } => {
            let ok = tr(locale, "一致確認済み", "Verified");
            if !display_name.is_empty() && !handle_domain.is_empty() {
                format!("{prefix}: {ok} ({display_name} · {handle_domain})")
            } else if !display_name.is_empty() {
                format!("{prefix}: {ok} ({display_name})")
            } else {
                format!("{prefix}: {ok}")
            }
        }
        OperatorVerificationStatus::Mismatch { detail } => {
            let label = tr(locale, "不一致", "Mismatch");
            if detail.is_empty() {
                format!("{prefix}: {label}")
            } else {
                format!("{prefix}: {label} ({detail})")
            }
        }
        OperatorVerificationStatus::Unconfirmed { detail } => {
            let label = tr(locale, "未確認", "Unconfirmed");
            if detail.is_empty() {
                format!("{prefix}: {label}")
            } else {
                format!("{prefix}: {label} ({detail})")
            }
        }
        OperatorVerificationStatus::Failure { detail } => {
            let label = tr(
                locale,
                "障害（資格保持）",
                "Service failure (credentials kept)",
            );
            if detail.is_empty() {
                format!("{prefix}: {label}")
            } else {
                format!("{prefix}: {label} ({detail})")
            }
        }
    }
}

/// Retry button label for connection-status recovery.
pub(crate) fn retry_button(locale: GatewayLocale) -> &'static str {
    tr(locale, "再試行", "Retry")
}

/// Compact Step2 header summary pairing connection phase and operator verification.
pub(crate) fn step2_compact_summary(
    locale: GatewayLocale,
    status: &ConnectionStatusState,
) -> String {
    let phase = phase_line(locale, status.phase, status.retry_count);
    let verify = verification_line(locale, &status.verification);
    format!("{phase} | {verify}")
}
