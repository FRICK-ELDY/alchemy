//! Terms-of-Service re-consent prompt state (x014a). Pure logic: no HTTP, no UI types.
//!
//! Guarantees:
//! - [`TosPrompt::begin_accept`] returns the version the user is **looking at** (the one
//!   [`TosPrompt::show_info`] last stored) and only while the prompt is [`TosPhase::Ready`]; a
//!   double click or a click while loading / accepting yields `None` (no second request).
//! - When auth answers "stale" the prompt re-shows the **new** version and goes back to
//!   `Ready`; consent is never sent on the user's behalf for a version they have not been shown.
//! - [`is_reconsent_error`] only recognizes world's `tos_reconsent_required` error code.
//!
//! Non-guarantees: the Terms text itself is not rendered (URL only); enforcement stays on the
//! servers (auth records consent bound to the presented version, world gates Token issue).

use serde::Deserialize;

/// world `403` JSON `error` code on Room Token / Allocation issue (x014a).
pub const WORLD_ERROR_CODE: &str = "tos_reconsent_required";

/// True when a join / host error message carries world's re-consent code.
pub fn is_reconsent_error(message: &str) -> bool {
    message.contains(WORLD_ERROR_CODE)
}

/// Published Terms version + its version-fixed URL (auth `GET|POST /api/v1/auth/tos`).
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub struct TosInfo {
    pub tos_version: String,
    pub tos_url: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TosPhase {
    /// Rejected by world; the published Terms have not been requested yet.
    Pending,
    /// `GET /tos` in flight.
    Loading,
    /// Version + URL shown; waiting for an explicit user action.
    Ready,
    /// `POST /tos` in flight for the shown version.
    Accepting,
    /// Could not load the Terms; user may close and retry the join.
    Failed,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TosPrompt {
    pub phase: TosPhase,
    /// The Terms currently displayed (set when `Ready` / `Accepting`).
    pub info: Option<TosInfo>,
    /// One-line explanation shown under the title (stale notice, errors).
    pub notice: String,
}

impl TosPrompt {
    pub fn pending() -> Self {
        Self {
            phase: TosPhase::Pending,
            info: None,
            notice: "Terms of Service were updated - loading...".into(),
        }
    }

    pub fn needs_fetch(&self) -> bool {
        self.phase == TosPhase::Pending
    }

    pub fn mark_loading(&mut self) {
        self.phase = TosPhase::Loading;
    }

    /// Display `info` and wait for an explicit agree action.
    pub fn show_info(&mut self, info: TosInfo, notice: impl Into<String>) {
        self.info = Some(info);
        self.notice = notice.into();
        self.phase = TosPhase::Ready;
    }

    /// Terms could not be loaded; nothing is shown as agreeable.
    pub fn fail(&mut self, message: impl Into<String>) {
        self.info = None;
        self.notice = message.into();
        self.phase = TosPhase::Failed;
    }

    /// Consent request failed (network / server); keep showing the same version.
    pub fn accept_failed(&mut self, message: impl Into<String>) {
        self.notice = message.into();
        self.phase = if self.info.is_some() {
            TosPhase::Ready
        } else {
            TosPhase::Failed
        };
    }

    /// Called while **no** auth job is in flight: an in-flight phase can then never complete
    /// (Leave / Logout bumped the epoch, worker died). `Loading` retries the fetch; `Accepting`
    /// returns to `Ready` so the user can press agree again (consent is idempotent per version).
    /// Returns true when the phase changed.
    pub fn recover_without_job(&mut self) -> bool {
        match self.phase {
            TosPhase::Loading => {
                self.phase = TosPhase::Pending;
                true
            }
            TosPhase::Accepting => {
                self.accept_failed("Interrupted - press I agree to retry");
                true
            }
            TosPhase::Pending | TosPhase::Ready | TosPhase::Failed => false,
        }
    }

    pub fn can_accept(&self) -> bool {
        self.phase == TosPhase::Ready && self.info.is_some()
    }

    /// Start consenting: returns the displayed version to send, or `None` if not agreeable now.
    pub fn begin_accept(&mut self) -> Option<String> {
        if !self.can_accept() {
            return None;
        }
        self.phase = TosPhase::Accepting;
        self.info.as_ref().map(|i| i.tos_version.clone())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn info(v: &str) -> TosInfo {
        TosInfo {
            tos_version: v.into(),
            tos_url: format!("https://example.test/terms/{v}"),
        }
    }

    #[test]
    fn recognizes_only_the_world_code() {
        assert!(is_reconsent_error(
            "issue guest Room Token failed status=403 body={\"error\":\"tos_reconsent_required\"}"
        ));
        assert!(is_reconsent_error(
            "tos_reconsent_required (403): accept ..."
        ));
        assert!(!is_reconsent_error("room access denied (sub_denied)"));
        assert!(!is_reconsent_error("content_rating_forbidden"));
        assert!(!is_reconsent_error(""));
    }

    #[test]
    fn tos_info_parses_auth_payloads() {
        // GET /tos
        let get: TosInfo = serde_json::from_str(
            r#"{"tos_version":"2026-07-03","tos_url":"https://x/t/2026-07-03"}"#,
        )
        .expect("get");
        assert_eq!(get, info_with("2026-07-03", "https://x/t/2026-07-03"));
        // 409 body: extra `errors` object is ignored.
        let stale: TosInfo = serde_json::from_str(
            r#"{"tos_version":"B","tos_url":"https://x/t/B","errors":{"code":"tos_version_stale"}}"#,
        )
        .expect("409");
        assert_eq!(stale.tos_version, "B");
    }

    fn info_with(v: &str, u: &str) -> TosInfo {
        TosInfo {
            tos_version: v.into(),
            tos_url: u.into(),
        }
    }

    #[test]
    fn accept_only_when_ready_and_binds_the_shown_version() {
        let mut p = TosPrompt::pending();
        assert!(p.needs_fetch());
        assert_eq!(p.begin_accept(), None, "nothing shown yet");

        p.mark_loading();
        assert!(!p.needs_fetch());
        assert_eq!(p.begin_accept(), None, "still loading");

        p.show_info(info("A"), "");
        assert!(p.can_accept());
        assert_eq!(p.begin_accept().as_deref(), Some("A"));
        assert_eq!(p.phase, TosPhase::Accepting);
        assert_eq!(p.begin_accept(), None, "no double submit while accepting");
    }

    #[test]
    fn stale_answer_reshows_new_version_and_requires_another_explicit_accept() {
        let mut p = TosPrompt::pending();
        p.mark_loading();
        p.show_info(info("A"), "");
        assert_eq!(p.begin_accept().as_deref(), Some("A"));

        // Auth says B is published: show B, do not consent on the user's behalf.
        p.show_info(info("B"), "Terms were updated (B) - review and agree again");
        assert_eq!(p.phase, TosPhase::Ready);
        assert_eq!(p.info.as_ref().map(|i| i.tos_version.as_str()), Some("B"));
        assert_eq!(p.begin_accept().as_deref(), Some("B"));
    }

    #[test]
    fn orphaned_in_flight_phases_recover() {
        let mut p = TosPrompt::pending();
        p.mark_loading();
        assert!(p.recover_without_job());
        assert!(p.needs_fetch(), "fetch is retried");

        p.show_info(info("A"), "");
        assert_eq!(p.begin_accept().as_deref(), Some("A"));
        assert!(p.recover_without_job());
        assert_eq!(p.phase, TosPhase::Ready);
        assert_eq!(p.begin_accept().as_deref(), Some("A"));

        // Settled phases are left alone.
        let mut p = TosPrompt::pending();
        assert!(!p.recover_without_job());
        p.show_info(info("A"), "");
        assert!(!p.recover_without_job());
        p.fail("x");
        assert!(!p.recover_without_job());
    }

    #[test]
    fn failures_never_leave_an_agreeable_unknown_version() {
        let mut p = TosPrompt::pending();
        p.mark_loading();
        p.fail("network down");
        assert_eq!(p.phase, TosPhase::Failed);
        assert!(!p.can_accept());
        assert_eq!(p.begin_accept(), None);

        // Accept failure keeps the shown version agreeable again (user may retry).
        let mut p = TosPrompt::pending();
        p.show_info(info("A"), "");
        assert_eq!(p.begin_accept().as_deref(), Some("A"));
        p.accept_failed("HTTP 500");
        assert_eq!(p.phase, TosPhase::Ready);
        assert_eq!(p.begin_accept().as_deref(), Some("A"));
    }
}
